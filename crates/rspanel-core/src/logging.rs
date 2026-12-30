//! Fixed-path rotating/compressed panel log storage and log reading helpers.
use chrono::Utc;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveInfo {
    pub name: String,
    pub size: u64,
    pub mtime_ms: i64,
}

#[derive(Clone)]
pub struct LogStore {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    dir: PathBuf,
    archive_dir: PathBuf,
    prefix: String,
    file: File,
    size: u64,
    max_bytes: u64,
    retention_days: u64,
    archive_max_bytes: u64,
    date_key: String,
}

fn ensure_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o750));
    }
    Ok(())
}

fn open_log_file(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o640);
    }
    let file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o640));
    }
    Ok(file)
}

fn ts_ms(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn unique_path(dir: &Path, stem: String, suffix: &str) -> PathBuf {
    let mut candidate = dir.join(format!("{stem}{suffix}"));
    let mut n = 1;
    while candidate.exists() {
        candidate = dir.join(format!("{stem}-{n}{suffix}"));
        n += 1;
    }
    candidate
}

fn compress_file(src: &Path, dst: &Path) -> io::Result<()> {
    let mut input = File::open(src)?;
    let output = File::create(dst)?;
    let mut encoder = GzEncoder::new(output, Compression::default());
    io::copy(&mut input, &mut encoder)?;
    encoder.finish()?.sync_all()?;
    Ok(())
}

pub fn prune_archives(archive_dir: &Path, retention_days: u64, max_bytes: u64) -> io::Result<()> {
    let Ok(rd) = fs::read_dir(archive_dir) else {
        return Ok(());
    };
    let mut files: Vec<(PathBuf, u64, i64)> = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".log.gz") {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let mtime = meta.modified().map(ts_ms).unwrap_or(0);
        files.push((path, meta.len(), mtime));
    }
    let cutoff = if retention_days > 0 {
        let now = Utc::now().timestamp_millis();
        Some(now - (retention_days as i64) * 86_400_000)
    } else {
        None
    };
    if let Some(cutoff) = cutoff {
        files.retain(|(path, _, mtime)| {
            if *mtime < cutoff {
                let _ = fs::remove_file(path);
                false
            } else {
                true
            }
        });
    }
    let mut total: u64 = files.iter().map(|(_, size, _)| *size).sum();
    if max_bytes > 0 && total > max_bytes {
        files.sort_by_key(|(_, _, mtime)| *mtime);
        for (path, size, _) in files {
            if total <= max_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(size);
            }
        }
    }
    Ok(())
}

impl LogStore {
    pub fn new(
        dir: impl AsRef<Path>,
        prefix: &str,
        max_bytes: u64,
        retention_days: u64,
        archive_max_bytes: u64,
    ) -> io::Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        ensure_dir(&dir)?;
        let archive_dir = dir.join("archive");
        ensure_dir(&archive_dir)?;
        let current_path = dir.join(format!("{prefix}.log"));
        let file = open_log_file(&current_path)?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        let date_key = Utc::now().format("%Y%m%d").to_string();
        let _ = prune_archives(&archive_dir, retention_days, archive_max_bytes);
        Ok(Self {
            inner: Arc::new(Mutex::new(Inner {
                dir,
                archive_dir,
                prefix: prefix.to_string(),
                file,
                size,
                max_bytes: max_bytes.max(1024),
                retention_days,
                archive_max_bytes,
                date_key,
            })),
        })
    }

    pub fn writer(&self) -> LogWriter {
        LogWriter {
            store: self.clone(),
        }
    }

    pub fn current_path(&self) -> PathBuf {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.dir.join(format!("{}.log", inner.prefix))
    }

    pub fn rotate_now(&self) -> io::Result<()> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::rotate_locked(&mut inner)
    }

    fn rotate_locked(inner: &mut Inner) -> io::Result<()> {
        inner.file.flush()?;
        let current_path = inner.dir.join(format!("{}.log", inner.prefix));
        if !current_path.exists() {
            inner.file = open_log_file(&current_path)?;
            inner.size = 0;
            return Ok(());
        }
        let stamp = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let pending = unique_path(
            &inner.dir,
            format!(".{}-{stamp}", inner.prefix),
            ".log.pending",
        );
        fs::rename(&current_path, &pending)?;
        inner.file = open_log_file(&current_path)?;
        inner.size = 0;
        inner.date_key = Utc::now().format("%Y%m%d").to_string();
        let archive = unique_path(
            &inner.archive_dir,
            format!("{}-{stamp}", inner.prefix),
            ".log.gz",
        );
        if let Err(err) = compress_file(&pending, &archive) {
            // Preserve the rotated data instead of losing it.
            let fallback = inner
                .archive_dir
                .join(format!("{}-{stamp}.log", inner.prefix));
            let _ = fs::rename(&pending, fallback);
            return Err(err);
        }
        let _ = fs::remove_file(&pending);
        let _ = prune_archives(
            &inner.archive_dir,
            inner.retention_days,
            inner.archive_max_bytes,
        );
        Ok(())
    }
}

#[derive(Clone)]
pub struct LogWriter {
    store: LogStore,
}

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut inner = self.store.inner.lock().unwrap_or_else(|e| e.into_inner());
        let today = Utc::now().format("%Y%m%d").to_string();
        let need_rotate = inner.date_key != today
            || (inner.size > 0 && inner.size.saturating_add(buf.len() as u64) > inner.max_bytes);
        if need_rotate {
            let prev = inner.file.try_clone()?;
            drop(prev);
            Self::rotate_locked_inner(&mut inner)?;
        }
        inner.file.write_all(buf)?;
        inner.file.flush()?;
        inner.size = inner.size.saturating_add(buf.len() as u64);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut inner = self.store.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.file.flush()
    }
}

impl LogWriter {
    fn rotate_locked_inner(inner: &mut Inner) -> io::Result<()> {
        LogStore::rotate_locked(inner)
    }
}

/// Read at most `max_bytes` from the tail of `path`, returning up to the last `lines` lines.
pub fn read_tail(path: &Path, lines: usize, max_bytes: usize) -> io::Result<(Vec<String>, bool)> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let max_bytes = max_bytes.max(1024) as u64;
    let truncated = len > max_bytes;
    if truncated {
        file.seek(SeekFrom::End(-(max_bytes as i64)))?;
    }
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    let mut all: Vec<String> = text.lines().map(|s| s.to_string()).collect();
    if truncated && !all.is_empty() {
        // Drop the potentially partial first line.
        all.remove(0);
    }
    let lines = lines.max(1);
    if all.len() > lines {
        all = all.split_off(all.len() - lines);
    }
    Ok((all, truncated))
}

pub fn list_archives(archive_dir: &Path) -> io::Result<Vec<ArchiveInfo>> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(archive_dir) else {
        return Ok(out);
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".log.gz") {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        out.push(ArchiveInfo {
            name,
            size: meta.len(),
            mtime_ms: meta.modified().map(ts_ms).unwrap_or(0),
        });
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.mtime_ms));
    Ok(out)
}

pub fn read_gzip_limited(path: &Path, max_bytes: usize) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut decoder = GzDecoder::new(file);
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = decoder.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if out.len() + n > max_bytes {
            let take = max_bytes.saturating_sub(out.len());
            out.extend_from_slice(&buf[..take]);
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_compresses_and_reads_tail() {
        let dir = std::env::temp_dir().join(format!("rspanel-log-test-{}", uuid::Uuid::now_v7()));
        let store = LogStore::new(&dir, "server", 1024, 30, 1_048_576).unwrap();
        let mut writer = store.writer();
        for i in 0..80 {
            writeln!(
                writer,
                "{{\"ts\":{i},\"level\":\"info\",\"message\":\"line-{i}-padding-padding-padding\"}}"
            )
            .unwrap();
        }
        let current = store.current_path();
        assert!(current.exists());
        let archives = list_archives(&dir.join("archive")).unwrap();
        assert!(
            !archives.is_empty(),
            "expected at least one compressed archive"
        );
        let data =
            read_gzip_limited(&dir.join("archive").join(&archives[0].name), 1_000_000).unwrap();
        let text = String::from_utf8_lossy(&data);
        assert!(text.contains("\"message\":\"line-"));
        let (tail, _) = read_tail(&current, 5, 4096).unwrap();
        assert_eq!(tail.len(), 5);
        assert!(tail.last().unwrap().contains("line-79"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_truncates_large_files() {
        let dir = std::env::temp_dir().join(format!("rspanel-log-tail-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.log");
        let mut f = File::create(&path).unwrap();
        for i in 0..2000 {
            writeln!(f, "line {i} {}", "x".repeat(100)).unwrap();
        }
        drop(f);
        let (tail, truncated) = read_tail(&path, 10, 4096).unwrap();
        assert!(truncated);
        assert_eq!(tail.len(), 10);
        assert!(tail.last().unwrap().contains("line 1999"));
        let _ = fs::remove_dir_all(&dir);
    }
}
