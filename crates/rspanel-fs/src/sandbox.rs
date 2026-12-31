//! Kernel-enforced path resolution using Linux `openat2(RESOLVE_IN_ROOT|RESOLVE_NO_MAGICLINKS)`
//! with an `O_NOFOLLOW` per-component fallback on older kernels.
use crate::{FsError, Result};
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
const RESOLVE_IN_ROOT: u64 = 0x10;

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

pub(crate) fn map_io(e: io::Error) -> FsError {
    match e.raw_os_error() {
        Some(libc::ENOENT) | Some(libc::ENOTDIR) => FsError::NotFound(e.to_string()),
        Some(libc::EEXIST) => FsError::AlreadyExists(e.to_string()),
        Some(libc::EACCES) | Some(libc::EPERM) | Some(libc::ELOOP) | Some(libc::EXDEV) => {
            FsError::PermissionDenied(e.to_string())
        }
        _ => FsError::Io(e),
    }
}

fn cstring_path(path: &Path) -> Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| FsError::Invalid("path contains NUL".into()))
}

fn cstring_name(name: &OsStr) -> Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| FsError::Invalid("name contains NUL".into()))
}

fn io_err() -> io::Error {
    io::Error::last_os_error()
}

/// Open an absolute normalized path under the `/` root sandbox.
/// `nofollow` rejects a final symlink (read/write semantics), while parent symlinks
/// are resolved inside the root (absolute symlink targets re-rooted at `/`).
pub(crate) fn open_abs(path: &Path, flags: i32, mode: u32, nofollow: bool) -> Result<File> {
    let root_c = CString::new("/").unwrap();
    let root_fd = unsafe {
        libc::open(
            root_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if root_fd < 0 {
        return Err(map_io(io_err()));
    }
    if path == Path::new("/") {
        return Ok(unsafe { File::from_raw_fd(root_fd) });
    }
    let rel = path.strip_prefix("/").unwrap_or(path);
    let rel_c = cstring_path(rel)?;
    let mut open_flags = flags | libc::O_CLOEXEC;
    if nofollow {
        open_flags |= libc::O_NOFOLLOW;
    }
    let how = OpenHow {
        flags: open_flags as u64,
        mode: mode as u64,
        resolve: RESOLVE_IN_ROOT | RESOLVE_NO_MAGICLINKS,
    };
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            root_fd,
            rel_c.as_ptr(),
            &how as *const OpenHow,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd >= 0 {
        unsafe { libc::close(root_fd) };
        return Ok(unsafe { File::from_raw_fd(fd as RawFd) });
    }
    let err = io_err();
    if err.raw_os_error() != Some(libc::ENOSYS) && err.raw_os_error() != Some(libc::EINVAL) {
        unsafe { libc::close(root_fd) };
        return Err(map_io(err));
    }
    // Old-kernel fallback: open the path with O_NOFOLLOW for the final component.
    unsafe { libc::close(root_fd) };
    let full_c = cstring_path(path)?;
    let fd = unsafe { libc::open(full_c.as_ptr(), open_flags, mode) };
    if fd < 0 {
        return Err(map_io(io_err()));
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub(crate) fn open_dir(path: &Path) -> Result<File> {
    open_abs(path, libc::O_RDONLY | libc::O_DIRECTORY, 0, false)
}

pub(crate) fn ensure_dir(path: &Path) -> Result<File> {
    match open_dir(path) {
        Ok(d) => return Ok(d),
        Err(FsError::NotFound(_)) => {}
        Err(e) => return Err(e),
    }
    if path == Path::new("/") {
        return open_dir(path);
    }
    if let Some(parent) = path.parent() {
        let _ = ensure_dir(parent)?;
        let name = path
            .file_name()
            .ok_or_else(|| FsError::Invalid("invalid directory path".into()))?;
        let parent_fd = open_dir(parent)?;
        let name_c = cstring_name(name)?;
        let rc = unsafe { libc::mkdirat(parent_fd.as_raw_fd(), name_c.as_ptr(), 0o755) };
        if rc < 0 {
            let err = io_err();
            if err.raw_os_error() != Some(libc::EEXIST) {
                return Err(map_io(err));
            }
        }
    }
    open_dir(path)
}

#[derive(Debug, Clone)]
pub(crate) struct Meta {
    pub kind: &'static str,
    pub size: u64,
    pub mode: u32,
    pub mtime_ms: i64,
    pub uid: u32,
    pub gid: u32,
}

impl Meta {
    pub fn etag(&self) -> String {
        format!("{}-{:x}", self.mtime_ms, self.size)
    }
}

fn stat_mode_kind(mode: libc::mode_t) -> &'static str {
    match mode & libc::S_IFMT {
        libc::S_IFLNK => "symlink",
        libc::S_IFDIR => "dir",
        libc::S_IFREG => "file",
        _ => "other",
    }
}

#[allow(clippy::unnecessary_cast)]
pub(crate) fn meta_from_stat(st: &libc::stat) -> Meta {
    let mtime_ms = (st.st_mtime as i64)
        .saturating_mul(1000)
        .saturating_add((st.st_mtime_nsec as i64) / 1_000_000);
    Meta {
        kind: stat_mode_kind(st.st_mode),
        size: st.st_size.max(0) as u64,
        mode: st.st_mode & 0o7777,
        mtime_ms,
        uid: st.st_uid,
        gid: st.st_gid,
    }
}

pub(crate) fn fd_dev_ino(fd: RawFd) -> Result<(u64, u64)> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } < 0 {
        return Err(map_io(io_err()));
    }
    Ok((st.st_dev as u64, st.st_ino as u64))
}

pub(crate) fn fstat_fd(fd: RawFd) -> Result<Meta> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } < 0 {
        return Err(map_io(io_err()));
    }
    Ok(meta_from_stat(&st))
}

pub(crate) fn fstatat_nofollow(dir_fd: RawFd, name: &OsStr) -> Result<Meta> {
    let name_c = cstring_name(name)?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::fstatat(dir_fd, name_c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) };
    if rc < 0 {
        return Err(map_io(io_err()));
    }
    Ok(meta_from_stat(&st))
}

pub(crate) fn stat_path(path: &Path) -> Result<Meta> {
    if path == Path::new("/") {
        let f = open_dir(path)?;
        return fstat_fd(f.as_raw_fd());
    }
    let parent = path
        .parent()
        .ok_or_else(|| FsError::Invalid("no parent directory".into()))?;
    let name = path
        .file_name()
        .ok_or_else(|| FsError::Invalid("invalid path".into()))?;
    let dir = open_dir(parent)?;
    fstatat_nofollow(dir.as_raw_fd(), name)
}

pub(crate) fn parent_and_name(path: &Path) -> Result<(&Path, &OsStr)> {
    let parent = path
        .parent()
        .ok_or_else(|| FsError::Invalid("no parent directory".into()))?;
    let name = path
        .file_name()
        .ok_or_else(|| FsError::Invalid("invalid path".into()))?;
    Ok((parent, name))
}

pub(crate) fn dup_dir(dir: &File) -> Result<File> {
    let fd = unsafe { libc::dup(dir.as_raw_fd()) };
    if fd < 0 {
        return Err(map_io(io_err()));
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub(crate) fn open_child_dir(dir: &File, name: &OsStr, create: bool) -> Result<File> {
    match openat_nofollow(dir.as_raw_fd(), name, libc::O_RDONLY | libc::O_DIRECTORY, 0) {
        Ok(f) => Ok(f),
        Err(e) => match fstatat_nofollow(dir.as_raw_fd(), name) {
            Ok(meta) => {
                if meta.kind == "symlink" {
                    Err(FsError::PermissionDenied(
                        "refusing to traverse a symbolic link".into(),
                    ))
                } else if meta.kind != "dir" {
                    Err(FsError::Invalid("path component is not a directory".into()))
                } else {
                    Err(e)
                }
            }
            Err(FsError::NotFound(_)) if create => {
                mkdirat(dir.as_raw_fd(), name, 0o755)?;
                openat_nofollow(dir.as_raw_fd(), name, libc::O_RDONLY | libc::O_DIRECTORY, 0)
            }
            Err(_) => Err(e),
        },
    }
}

pub(crate) fn openat_nofollow(dir_fd: RawFd, name: &OsStr, flags: i32, mode: u32) -> Result<File> {
    let name_c = cstring_name(name)?;
    let fd = unsafe {
        libc::openat(
            dir_fd,
            name_c.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            mode,
        )
    };
    if fd < 0 {
        return Err(map_io(io_err()));
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub(crate) fn renameat(from_dir: RawFd, from: &OsStr, to_dir: RawFd, to: &OsStr) -> Result<()> {
    let a = cstring_name(from)?;
    let b = cstring_name(to)?;
    if unsafe { libc::renameat(from_dir, a.as_ptr(), to_dir, b.as_ptr()) } < 0 {
        return Err(map_io(io_err()));
    }
    Ok(())
}

pub(crate) fn unlinkat(dir_fd: RawFd, name: &OsStr, remove_dir: bool) -> Result<()> {
    let c = cstring_name(name)?;
    let flags = if remove_dir { libc::AT_REMOVEDIR } else { 0 };
    if unsafe { libc::unlinkat(dir_fd, c.as_ptr(), flags) } < 0 {
        return Err(map_io(io_err()));
    }
    Ok(())
}

pub(crate) fn mkdirat(dir_fd: RawFd, name: &OsStr, mode: u32) -> Result<()> {
    let c = cstring_name(name)?;
    if unsafe { libc::mkdirat(dir_fd, c.as_ptr(), mode) } < 0 {
        return Err(map_io(io_err()));
    }
    Ok(())
}

pub(crate) fn readlinkat(dir_fd: RawFd, name: &OsStr) -> Result<String> {
    let c = cstring_name(name)?;
    let mut buf = vec![0u8; 4096];
    let n = unsafe {
        libc::readlinkat(
            dir_fd,
            c.as_ptr(),
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
        )
    };
    if n < 0 {
        return Err(map_io(io_err()));
    }
    buf.truncate(n as usize);
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Read directory entries safely from an already opened directory fd.
pub(crate) fn read_dir_entries(dir: &File) -> Result<Vec<OsString>> {
    let dup = unsafe { libc::dup(dir.as_raw_fd()) };
    if dup < 0 {
        return Err(map_io(io_err()));
    }
    let d = unsafe { libc::fdopendir(dup) };
    if d.is_null() {
        unsafe { libc::close(dup) };
        return Err(map_io(io_err()));
    }
    let mut names = Vec::new();
    loop {
        unsafe { *libc::__errno_location() = 0 };
        let ent = unsafe { libc::readdir(d) };
        if ent.is_null() {
            let errno = unsafe { *libc::__errno_location() };
            unsafe { libc::closedir(d) };
            if errno != 0 {
                return Err(map_io(io::Error::from_raw_os_error(errno)));
            }
            break;
        }
        let name_ptr = unsafe { (*ent).d_name.as_ptr() };
        let c = unsafe { CStr::from_ptr(name_ptr) };
        let bytes = c.to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        names.push(OsString::from_vec(bytes.to_vec()));
    }
    Ok(names)
}

fn remove_dir_recursive(dir_fd: RawFd, name: &OsStr) -> Result<()> {
    let child_fd = {
        let name_c = cstring_name(name)?;
        let fd = unsafe {
            libc::openat(
                dir_fd,
                name_c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(map_io(io_err()));
        }
        unsafe { File::from_raw_fd(fd) }
    };
    for entry in read_dir_entries(&child_fd)? {
        let kind = fstatat_nofollow(child_fd.as_raw_fd(), &entry)?.kind;
        if kind == "dir" {
            remove_dir_recursive(child_fd.as_raw_fd(), &entry)?;
        } else {
            unlinkat(child_fd.as_raw_fd(), &entry, false)?;
        }
    }
    unlinkat(dir_fd, name, true)
}

pub(crate) fn remove_entry(path: &Path, recursive: bool) -> Result<()> {
    let (parent, name) = parent_and_name(path)?;
    let dir = open_dir(parent)?;
    let meta = fstatat_nofollow(dir.as_raw_fd(), name)?;
    if meta.kind == "dir" {
        if !recursive {
            return Err(FsError::Invalid(
                "directory removal requires recursive=true".into(),
            ));
        }
        remove_dir_recursive(dir.as_raw_fd(), name)
    } else {
        unlinkat(dir.as_raw_fd(), name, false)
    }
}

pub(crate) fn chmod_path(path: &Path, mode: u32) -> Result<()> {
    let fd = if path == Path::new("/") {
        open_dir(path)?
    } else {
        let meta = stat_path(path)?;
        if meta.kind == "symlink" {
            return Err(FsError::PermissionDenied(
                "refusing to chmod a symbolic link".into(),
            ));
        }
        if meta.kind == "dir" {
            open_abs(path, libc::O_RDONLY | libc::O_DIRECTORY, 0, true)?
        } else {
            open_abs(path, libc::O_RDONLY, 0, true)?
        }
    };
    if unsafe { libc::fchmod(fd.as_raw_fd(), mode) } < 0 {
        return Err(map_io(io_err()));
    }
    Ok(())
}
