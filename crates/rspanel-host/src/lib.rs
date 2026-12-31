//! Host metrics, process and systemd service inspection.
pub mod toolbox;
use rspanel_proto::*;
use std::collections::HashMap;
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HostError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("command failed: {0}")]
    Command(String),
    #[error("invalid input: {0}")]
    Invalid(String),
}
pub type Result<T> = std::result::Result<T, HostError>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuTimes {
    pub idle: u64,
    pub total: u64,
}

pub fn parse_proc_stat(line: &str) -> Option<CpuTimes> {
    let mut it = line.split_whitespace();
    if it.next()? != "cpu" {
        return None;
    }
    let vals: Vec<u64> = it.filter_map(|v| v.parse::<u64>().ok()).collect();
    if vals.len() < 4 {
        return None;
    }
    // user nice system idle iowait irq softirq steal guest guest_nice
    let idle = vals[3] + vals.get(4).copied().unwrap_or(0);
    let total: u64 = vals.iter().take(8).sum();
    Some(CpuTimes { idle, total })
}

#[derive(Debug, Default)]
pub struct HostCollector {
    prev_cpu: Option<CpuTimes>,
    prev_net: HashMap<String, (u64, u64)>,
    prev_net_ts: Option<i64>,
}

impl HostCollector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn collect(&mut self, host_id: &str) -> Result<HostOverview> {
        let now = chrono::Utc::now().timestamp_millis();
        let cpu_times = fs::read_to_string("/proc/stat")
            .ok()
            .and_then(|s| s.lines().next().and_then(parse_proc_stat));
        let cpu_pct = match (self.prev_cpu, cpu_times) {
            (Some(prev), Some(cur)) if cur.total > prev.total => {
                let dt = (cur.total - prev.total) as f64;
                let di = cur.idle.saturating_sub(prev.idle) as f64;
                ((dt - di) / dt * 100.0).clamp(0.0, 100.0)
            }
            _ => 0.0,
        };
        if let Some(cur) = cpu_times {
            self.prev_cpu = Some(cur);
        }
        let mem = parse_meminfo(&fs::read_to_string("/proc/meminfo").unwrap_or_default());
        let load = parse_loadavg(&fs::read_to_string("/proc/loadavg").unwrap_or_default());
        let uptime_secs = fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| {
                s.split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<f64>().ok())
            })
            .unwrap_or(0.0) as u64;
        let static_info = StaticInfo::collect();
        let disks = collect_disks();
        let networks = collect_networks(&mut self.prev_net, &mut self.prev_net_ts, now);
        Ok(HostOverview {
            host_id: host_id.to_string(),
            hostname: static_info.hostname,
            os: static_info.os,
            kernel: static_info.kernel,
            arch: static_info.arch,
            uptime_secs,
            cpu_count: static_info.cpu_count,
            cpu_model: static_info.cpu_model,
            cpu_usage_pct: (cpu_pct * 10.0).round() / 10.0,
            load,
            mem_total_bytes: mem.total,
            mem_used_bytes: mem.total.saturating_sub(mem.available),
            mem_available_bytes: mem.available,
            swap_total_bytes: mem.swap_total,
            swap_used_bytes: mem.swap_total.saturating_sub(mem.swap_free),
            disks,
            networks,
            process_count: fs::read_dir("/proc")
                .map(|rd| {
                    rd.filter_map(|e| e.ok())
                        .filter(|e| {
                            e.file_name()
                                .to_string_lossy()
                                .chars()
                                .all(|c| c.is_ascii_digit())
                        })
                        .count()
                })
                .unwrap_or(0),
            timestamp_ms: now,
        })
    }
}

struct StaticInfo {
    hostname: String,
    os: String,
    kernel: String,
    arch: String,
    cpu_count: usize,
    cpu_model: String,
}
impl StaticInfo {
    fn collect() -> Self {
        let hostname = fs::read_to_string("/proc/sys/kernel/hostname")
            .unwrap_or_else(|_| "unknown".into())
            .trim()
            .to_string();
        let os = fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|s| {
                s.lines().find(|l| l.starts_with("PRETTY_NAME=")).map(|l| {
                    l.trim_start_matches("PRETTY_NAME=")
                        .trim_matches('"')
                        .to_string()
                })
            })
            .unwrap_or_else(|| "Linux".into());
        let kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
            .unwrap_or_default()
            .trim()
            .to_string();
        let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let cpu_model = cpuinfo
            .lines()
            .find(|l| l.starts_with("model name") || l.starts_with("Processor"))
            .and_then(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()))
            .unwrap_or_else(|| "unknown".into());
        let cpu_count = cpuinfo
            .lines()
            .filter(|l| l.starts_with("processor"))
            .count()
            .max(1);
        Self {
            hostname,
            os,
            kernel,
            arch: std::env::consts::ARCH.to_string(),
            cpu_count,
            cpu_model,
        }
    }
}

#[derive(Default)]
pub struct MemInfo {
    pub total: u64,
    pub available: u64,
    pub swap_total: u64,
    pub swap_free: u64,
}

pub fn parse_meminfo(text: &str) -> MemInfo {
    let mut m = MemInfo::default();
    let mut free = 0u64;
    for line in text.lines() {
        let Some((k, rest)) = line.split_once(':') else {
            continue;
        };
        let kb = rest
            .split_whitespace()
            .next()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let bytes = kb.saturating_mul(1024);
        match k.trim() {
            "MemTotal" => m.total = bytes,
            "MemAvailable" => m.available = bytes,
            "MemFree" => free = bytes,
            "SwapTotal" => m.swap_total = bytes,
            "SwapFree" => m.swap_free = bytes,
            _ => {}
        }
    }
    if m.available == 0 {
        m.available = free;
    }
    m
}

pub fn parse_loadavg(text: &str) -> LoadAvg {
    let vals: Vec<f64> = text
        .split_whitespace()
        .take(3)
        .filter_map(|v| v.parse().ok())
        .collect();
    LoadAvg {
        one: vals.first().copied().unwrap_or(0.0),
        five: vals.get(1).copied().unwrap_or(0.0),
        fifteen: vals.get(2).copied().unwrap_or(0.0),
    }
}

fn statvfs_for(path: &str) -> Option<(u64, u64, u64)> {
    let c = CString::new(path.as_bytes()).ok()?;
    let mut buf: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c.as_ptr(), &mut buf) };
    if rc != 0 {
        return None;
    }
    let bsize = buf.f_frsize as u64;
    let total = buf.f_blocks as u64 * bsize;
    let free = buf.f_bavail as u64 * bsize;
    let avail = buf.f_bfree as u64 * bsize;
    Some((total, total.saturating_sub(free), avail))
}

fn collect_disks() -> Vec<DiskUsage> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if let Ok(text) = fs::read_to_string("/proc/mounts") {
        for line in text.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 3 {
                continue;
            }
            let (device, mount, fs_type) = (parts[0], parts[1], parts[2]);
            if !matches!(
                fs_type,
                "ext2"
                    | "ext3"
                    | "ext4"
                    | "xfs"
                    | "btrfs"
                    | "f2fs"
                    | "vfat"
                    | "ntfs"
                    | "ntfs3"
                    | "overlay"
            ) {
                continue;
            }
            if !seen.insert(mount.to_string()) {
                continue;
            }
            if let Some((total, used, avail)) = statvfs_for(mount) {
                if total == 0 {
                    continue;
                }
                out.push(DiskUsage {
                    mount: mount.to_string(),
                    device: device.to_string(),
                    fs_type: fs_type.to_string(),
                    total_bytes: total,
                    used_bytes: used,
                    available_bytes: avail,
                    usage_pct: ((used as f64 / total as f64) * 1000.0).round() / 10.0,
                });
            }
        }
    }
    out
}

fn collect_networks(
    prev: &mut HashMap<String, (u64, u64)>,
    prev_ts: &mut Option<i64>,
    now: i64,
) -> Vec<NetworkInterface> {
    let mut out = Vec::new();
    let Ok(text) = fs::read_to_string("/proc/net/dev") else {
        return out;
    };
    let dt = prev_ts
        .map(|t| (now - t) as f64 / 1000.0)
        .filter(|d| *d > 0.0);
    for line in text.lines().skip(2) {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        let fields: Vec<&str> = rest.split_whitespace().collect();
        if fields.len() < 16 {
            continue;
        }
        let rx: u64 = fields[0].parse().unwrap_or(0);
        let tx: u64 = fields[8].parse().unwrap_or(0);
        let (rx_rate, tx_rate) = if let (Some((prx, ptx)), Some(dt)) = (prev.get(name).copied(), dt)
        {
            (
                (rx.saturating_sub(prx) as f64 / dt),
                (tx.saturating_sub(ptx) as f64 / dt),
            )
        } else {
            (0.0, 0.0)
        };
        prev.insert(name.to_string(), (rx, tx));
        let is_up = fs::read_to_string(format!("/sys/class/net/{name}/operstate"))
            .map(|s| s.trim() == "up")
            .unwrap_or(true);
        out.push(NetworkInterface {
            name: name.to_string(),
            rx_bytes_total: rx,
            tx_bytes_total: tx,
            rx_rate_bps: rx_rate,
            tx_rate_bps: tx_rate,
            is_up,
        });
    }
    *prev_ts = Some(now);
    out
}

fn page_size() -> u64 {
    let s = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if s > 0 { s as u64 } else { 4096 }
}

fn uid_name(uid: u32) -> Option<String> {
    // parse /etc/passwd (simple, avoids NSS dependency for baseline)
    let text = fs::read_to_string("/etc/passwd").ok()?;
    for line in text.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() >= 3 && parts[2].parse::<u32>().ok() == Some(uid) {
            return Some(parts[0].to_string());
        }
    }
    None
}

pub fn list_processes(sort: Option<&str>, limit: usize) -> Result<ProcessListResponse> {
    let page = page_size();
    let uptime = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| {
            s.split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok())
        })
        .unwrap_or(1.0);
    let clk = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let hz = if clk > 0 { clk as f64 } else { 100.0 };
    let mut items = Vec::new();
    let Ok(rd) = fs::read_dir("/proc") else {
        return Ok(ProcessListResponse { items, total: 0 });
    };
    for entry in rd.flatten() {
        let name = entry.file_name();
        let Some(pid_str) = name.to_str() else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<i32>() else {
            continue;
        };
        let Ok(stat_text) = fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some(lp) = stat_text.rfind(')') else {
            continue;
        };
        let Some(op) = stat_text.find('(') else {
            continue;
        };
        let comm = &stat_text[op + 1..lp];
        let rest: Vec<&str> = stat_text[lp + 1..].split_whitespace().collect();
        if rest.len() < 22 {
            continue;
        }
        let state = rest[0].to_string();
        let ppid = rest[1].parse::<i32>().unwrap_or(0);
        let utime: u64 = rest[11].parse().unwrap_or(0);
        let stime: u64 = rest[12].parse().unwrap_or(0);
        let starttime: u64 = rest[19].parse().unwrap_or(0);
        let rss_pages: u64 = rest[21].parse().unwrap_or(0);
        let cpu_pct =
            ((utime + stime) as f64 / hz / uptime.max(0.01) * 100.0 * 10.0).round() / 10.0;
        let user = fs::read_to_string(entry.path().join("status"))
            .ok()
            .and_then(|s| {
                s.lines().find(|l| l.starts_with("Uid:")).and_then(|l| {
                    l.split_whitespace()
                        .nth(1)
                        .and_then(|v| v.parse::<u32>().ok())
                })
            })
            .and_then(uid_name);
        let boot_time = chrono::Utc::now().timestamp_millis() - (uptime * 1000.0) as i64;
        let started_at = Some(boot_time + (starttime as f64 / hz * 1000.0) as i64);
        items.push(ProcessInfo {
            pid,
            ppid,
            name: comm.to_string(),
            user,
            state,
            cpu_pct,
            mem_rss_bytes: rss_pages * page,
            started_at,
        });
    }
    match sort.unwrap_or("cpu") {
        "cpu" => items.sort_by(|a, b| {
            b.cpu_pct
                .partial_cmp(&a.cpu_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        }),
        "mem" => items.sort_by_key(|a| std::cmp::Reverse(a.mem_rss_bytes)),
        "pid" => items.sort_by_key(|p| p.pid),
        other => return Err(HostError::Invalid(format!("unsupported sort: {other}"))),
    }
    let total = items.len();
    items.truncate(limit.clamp(1, 2000));
    Ok(ProcessListResponse { items, total })
}

pub fn kill_process(pid: i32, signal: &str) -> Result<()> {
    if pid <= 1 {
        return Err(HostError::Invalid("refusing to signal pid <= 1".into()));
    }
    let sig = match signal {
        "TERM" | "term" => libc::SIGTERM,
        "KILL" | "kill" => libc::SIGKILL,
        _ => return Err(HostError::Invalid("signal must be TERM or KILL".into())),
    };
    let rc = unsafe { libc::kill(pid, sig) };
    if rc == 0 {
        Ok(())
    } else {
        Err(HostError::Command(format!(
            "kill failed: {}",
            std::io::Error::last_os_error()
        )))
    }
}

pub fn valid_unit(unit: &str) -> bool {
    !unit.is_empty()
        && unit.len() <= 128
        && unit
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '@' | '-' | '\\'))
}

pub fn list_services() -> Result<ServiceListResponse> {
    let out = Command::new("systemctl")
        .args([
            "list-units",
            "--type=service",
            "--all",
            "--no-pager",
            "--plain",
            "--no-legend",
        ])
        .output()?;
    if !out.status.success() {
        return Err(HostError::Command(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    let mut items = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let line = line.trim().trim_start_matches('●').trim();
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let unit = parts[0].to_string();
        if !unit.ends_with(".service") {
            continue;
        }
        let description = parts[4..].join(" ");
        items.push(ServiceInfo {
            unit,
            load_state: parts[1].to_string(),
            active_state: parts[2].to_string(),
            sub_state: parts[3].to_string(),
            description,
        });
        if items.len() >= 1000 {
            break;
        }
    }
    Ok(ServiceListResponse { items })
}

pub fn service_action(unit: &str, action: &str) -> Result<String> {
    if !valid_unit(unit) {
        return Err(HostError::Invalid("invalid systemd unit name".into()));
    }
    let verb = match action {
        "start" | "stop" | "restart" | "reload" | "enable" | "disable" => action,
        _ => return Err(HostError::Invalid("unsupported service action".into())),
    };
    let out = Command::new("systemctl").args([verb, unit]).output()?;
    if out.status.success() {
        Ok(format!("{unit}: {verb} ok"))
    } else {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(HostError::Command(if msg.is_empty() {
            format!("systemctl {verb} {unit} failed")
        } else {
            msg
        }))
    }
}

pub fn service_logs(unit: &str, lines: usize) -> Result<String> {
    if !valid_unit(unit) {
        return Err(HostError::Invalid("invalid systemd unit name".into()));
    }
    let n = lines.clamp(1, 2000).to_string();
    let out = Command::new("journalctl")
        .args(["-u", unit, "-n", &n, "--no-pager", "-o", "short-iso"])
        .output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout)
            .chars()
            .take(256 * 1024)
            .collect())
    } else {
        Err(HostError::Command(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ))
    }
}

pub fn command_exists(name: &str) -> bool {
    if name.contains('/') {
        return Path::new(name).is_file();
    }
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|p| p.join(name).is_file()))
        .unwrap_or(false)
}

pub fn os_info_json() -> serde_json::Value {
    let info = StaticInfo::collect();
    serde_json::json!({ "hostname": info.hostname, "os": info.os, "kernel": info.kernel, "arch": info.arch, "cpu_model": info.cpu_model, "cpu_count": info.cpu_count })
}

#[allow(dead_code)]
fn path_bytes(p: &Path) -> &[u8] {
    p.as_os_str().as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_proc_stat_basic() {
        let t = parse_proc_stat("cpu  10 2 3 100 5 1 0 0 0 0").unwrap();
        assert_eq!(t.idle, 105);
        assert_eq!(t.total, 121);
        assert!(parse_proc_stat("cpu0 1 2 3 4").is_none());
    }
    #[test]
    fn parse_meminfo_basic() {
        let m = parse_meminfo(
            "MemTotal: 1000 kB\nMemAvailable: 400 kB\nSwapTotal: 100 kB\nSwapFree: 20 kB\n",
        );
        assert_eq!(m.total, 1024000);
        assert_eq!(m.available, 409600);
        assert_eq!(m.swap_total - m.swap_free, 81920);
    }
    #[test]
    fn collect_smoke() {
        let mut c = HostCollector::new();
        let h = c.collect("local").unwrap();
        assert_eq!(h.host_id, "local");
        assert!(h.cpu_count >= 1);
        assert!(h.mem_total_bytes > 0);
        let p = list_processes(Some("pid"), 5).unwrap();
        assert!(p.items.iter().any(|x| x.pid == std::process::id() as i32) || p.total > 0);
        assert!(valid_unit("nginx.service") && !valid_unit("bad;unit"));
    }
}
