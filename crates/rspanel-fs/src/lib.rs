//! Safe-ish filesystem operations used by the privileged agent.
use base64::Engine;
use rspanel_proto::*;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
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

pub fn list_dir(
    path: &str,
    show_hidden: bool,
    sort: Option<&str>,
    limit: usize,
    offset: usize,
) -> Result<FileListResponse> {
    let p = normalize(path)?;
    let mut entries = Vec::new();
    for item in fs::read_dir(&p)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let ep = item.path();
        let meta = fs::symlink_metadata(&ep)?;
        entries.push(entry_for(&ep, &meta));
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
    let meta = fs::symlink_metadata(&p)?;
    Ok(FileStat {
        path: p.to_string_lossy().into_owned(),
        kind: kind_of(&meta).into(),
        size: meta.len(),
        mode: meta.permissions().mode() & 0o7777,
        mtime_ms: ts_ms(meta.modified().unwrap_or(UNIX_EPOCH)),
        uid: meta.uid(),
        gid: meta.gid(),
        etag: etag_of(&meta),
    })
}

pub fn read_file(path: &str, offset: u64, length: u64, max_bytes: u64) -> Result<FileReadResponse> {
    let p = normalize(path)?;
    let meta = fs::metadata(&p)?;
    if !meta.is_file() {
        return Err(FsError::Invalid("not a regular file".into()));
    }
    let max_len = length.min(max_bytes).min(8 * 1024 * 1024) as usize;
    let mut f = File::open(&p)?;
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
        size: meta.len(),
        offset,
        length: read as u64,
        content_base64: base64::engine::general_purpose::STANDARD.encode(buf),
        etag: etag_of(&meta),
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
    if !parent.is_dir() {
        return Err(FsError::NotFound(format!(
            "parent directory not found: {}",
            parent.display()
        )));
    }
    let existing = fs::metadata(&p).ok();
    if let (Some(expected), Some(meta)) = (expected_etag, &existing) {
        let actual = etag_of(meta);
        if expected != actual {
            return Err(FsError::Conflict {
                expected: expected.to_string(),
                actual,
            });
        }
    }
    if existing.as_ref().map(|m| m.is_dir()).unwrap_or(false) {
        return Err(FsError::Invalid("target is a directory".into()));
    }
    let tmp_name = format!(".rspanel-tmp-{}", uuid::Uuid::now_v7());
    let tmp = parent.join(tmp_name);
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true).mode(0o600);
    {
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if let Some(meta) = &existing {
        let _ = fs::set_permissions(
            &tmp,
            fs::Permissions::from_mode(meta.permissions().mode() & 0o7777),
        );
    } else {
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644));
    }
    if let Err(e) = fs::rename(&tmp, &p) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    stat(&p.to_string_lossy())
}

pub fn mkdir(path: &str, parents: bool) -> Result<()> {
    let p = normalize(path)?;
    if is_protected_write(&p) {
        return Err(FsError::PermissionDenied("protected system path".into()));
    }
    if parents {
        fs::create_dir_all(&p)?;
    } else {
        fs::create_dir(&p)?;
    }
    Ok(())
}

pub fn rename(from: &str, to: &str) -> Result<()> {
    let a = normalize(from)?;
    let b = normalize(to)?;
    if is_protected_write(&a) || is_protected_write(&b) {
        return Err(FsError::PermissionDenied("protected system path".into()));
    }
    if b.exists() {
        return Err(FsError::AlreadyExists(b.to_string_lossy().into_owned()));
    }
    fs::rename(a, b)?;
    Ok(())
}

pub fn remove(path: &str, recursive: bool, confirm_name: Option<&str>) -> Result<()> {
    let p = normalize(path)?;
    if is_protected_write(&p) || p == Path::new("/") {
        return Err(FsError::PermissionDenied("protected path".into()));
    }
    let meta = fs::symlink_metadata(&p)?;
    if meta.is_dir() {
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
        fs::remove_dir_all(&p)?;
    } else {
        fs::remove_file(&p)?;
    }
    Ok(())
}

pub fn chmod(path: &str, mode: &str) -> Result<()> {
    let p = normalize(path)?;
    let bits = u32::from_str_radix(mode.trim_start_matches('0'), 8)
        .map_err(|_| FsError::Invalid("mode must be octal like 0644".into()))?;
    if bits > 0o7777 {
        return Err(FsError::Invalid("mode out of range".into()));
    }
    fs::set_permissions(&p, fs::Permissions::from_mode(bits))?;
    Ok(())
}

pub fn archive_tar_gz(paths: &[String], destination: &str) -> Result<()> {
    let dest = normalize(destination)?;
    if is_protected_write(&dest) {
        return Err(FsError::PermissionDenied("protected system path".into()));
    }
    let tmp = dest.with_extension(format!("tmp-{}", uuid::Uuid::now_v7()));
    let file = File::create(&tmp)?;
    let enc = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut tar = tar::Builder::new(enc);
    for raw in paths {
        let p = normalize(raw)?;
        let meta = fs::symlink_metadata(&p)?;
        let name = p.strip_prefix("/").unwrap_or(&p).to_path_buf();
        if meta.is_dir() {
            tar.append_dir_all(&name, &p)?;
        } else {
            tar.append_path_with_name(&p, &name)?;
        }
    }
    let enc = tar.into_inner()?;
    let file = enc.finish()?;
    file.sync_all()?;
    fs::rename(&tmp, &dest)?;
    Ok(())
}

pub fn extract_tar_gz(archive: &str, destination: &str) -> Result<()> {
    let arc = normalize(archive)?;
    let dest = normalize(destination)?;
    if is_protected_write(&dest) {
        return Err(FsError::PermissionDenied("protected system path".into()));
    }
    fs::create_dir_all(&dest)?;
    let file = File::open(&arc)?;
    let dec = flate2::read::GzDecoder::new(file);
    let mut tar = tar::Archive::new(dec);
    let mut count = 0usize;
    for entry in tar.entries()? {
        let mut entry = entry?;
        count += 1;
        if count > 10_000 {
            return Err(FsError::Invalid("archive has too many entries".into()));
        }
        let path = entry.path()?.into_owned();
        for comp in path.components() {
            match comp {
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(FsError::Invalid("unsafe archive entry".into()));
                }
                _ => {}
            }
        }
        let out = dest.join(&path);
        // Symlinks/hardlinks are skipped for safety in this baseline.
        let kind = entry.header().entry_type();
        if kind.is_symlink() || kind.is_hard_link() {
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        entry.unpack(&out)?;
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
}
