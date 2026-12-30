//! Linux (and, with fewer readings, other Unix systems).

use super::{Cpu, CpuTimes, Volume};
use crate::checks::{Battery, Protection};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

fn read(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

pub fn is_admin() -> bool {
    unsafe { libc::geteuid() == 0 }
}

pub fn local_time(ts: i64) -> [u16; 6] {
    unsafe {
        #[allow(deprecated)] // only a note about musl's future type width
        let t = ts as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        [(tm.tm_year + 1900) as u16, (tm.tm_mon + 1) as u16, tm.tm_mday as u16, tm.tm_hour as u16, tm.tm_min as u16, tm.tm_sec as u16]
    }
}

pub fn processors() -> Vec<Cpu> {
    parse_cpuinfo(&read("/proc/cpuinfo").unwrap_or_default())
}

fn parse_cpuinfo(text: &str) -> Vec<Cpu> {
    let mut all: std::collections::BTreeMap<String, Cpu> = Default::default();
    for block in text.split("\n\n") {
        let get = |k: &str| block.lines().find_map(|l| l.split_once(':').filter(|(n, _)| n.trim() == k).map(|(_, v)| v.trim().to_string()));
        let Some(name) = get("model name") else { continue };
        let c = all.entry(get("physical id").unwrap_or_default()).or_insert(Cpu { name, cores: 0, threads: 0 });
        c.threads += 1;
        c.cores = get("cpu cores").and_then(|n| n.parse().ok()).unwrap_or(c.threads);
    }
    all.into_values().collect()
}

/// Mount points on a disk, for example "/" and "/home" on /dev/sda.
pub fn drives_of(device: &str) -> Vec<String> {
    let Some(disk) = device.strip_prefix("/dev/").filter(|d| !d.is_empty()) else { return vec![] };
    let mut out: Vec<String> = vec![];
    for line in read("/proc/mounts").unwrap_or_default().lines() {
        let mut f = line.split_whitespace();
        let (Some(part), Some(mount)) = (f.next().and_then(|d| d.strip_prefix("/dev/")), f.next()) else { continue };
        // smartctl says nvme0 where the partitions are nvme0n1p1.
        let on = part.strip_prefix(disk).is_some_and(|r| if disk.starts_with("nvme") { r.is_empty() || r.starts_with(['n', 'p']) } else { r.bytes().all(|b| b.is_ascii_digit()) });
        let mount = mount.replace("\\040", " ");
        if on && !out.contains(&mount) {
            out.push(mount);
        }
    }
    out
}

pub fn uptime_seconds() -> i64 {
    read("/proc/uptime").and_then(|s| s.split('.').next()?.parse().ok()).unwrap_or(0)
}

pub fn cpu_times() -> Option<CpuTimes> {
    let text = read("/proc/stat")?;
    // user nice system idle iowait irq softirq steal (guest time is in user)
    let v: Vec<u64> = text.lines().next()?.split_whitespace().skip(1).take(8).filter_map(|n| n.parse().ok()).collect();
    let total: u64 = v.iter().sum();
    let idle = v.get(3)? + v.get(4).unwrap_or(&0);
    Some(CpuTimes { busy: total.saturating_sub(idle), total })
}

fn meminfo(key: &str) -> Option<f64> {
    read("/proc/meminfo")?.lines().find(|l| l.starts_with(key))?.split_whitespace().nth(1)?.parse().ok()
}

pub fn memory_percent() -> Option<f64> {
    let total = meminfo("MemTotal:")?;
    Some((total - meminfo("MemAvailable:")?) / total * 100.0)
}

pub fn swap_percent() -> Option<f64> {
    let total = meminfo("SwapTotal:")?;
    Some(if total == 0.0 { -1.0 } else { (total - meminfo("SwapFree:")?) / total * 100.0 })
}

/// The hottest value of each sensor chip.
pub fn system_temperatures() -> Vec<(String, f64)> {
    let mut all: std::collections::BTreeMap<String, f64> = Default::default();
    let mut add = |name: String, milli: Option<f64>| {
        if let Some(t) = milli.map(|m| m / 1000.0).filter(|t| *t > 0.0 && *t < 150.0) {
            let e = all.entry(if name.is_empty() { "sensor".into() } else { name }).or_insert(t);
            *e = e.max(t);
        }
    };
    let temp = |p: &Path| read(p).and_then(|s| s.parse::<f64>().ok());
    for e in fs::read_dir("/sys/class/thermal").into_iter().flatten().flatten() {
        add(read(e.path().join("type")).unwrap_or_default(), temp(&e.path().join("temp")));
    }
    for e in fs::read_dir("/sys/class/hwmon").into_iter().flatten().flatten() {
        let name = read(e.path().join("name")).unwrap_or_default();
        if name == "nvme" || name == "drivetemp" {
            continue; // disks have their own temperature limits
        }
        for i in 1..=16 {
            add(name.clone(), temp(&e.path().join(format!("temp{i}_input"))));
        }
    }
    all.into_iter().collect()
}

pub fn volumes() -> Vec<Volume> {
    let mut seen = vec![];
    let mut out = vec![];
    for line in read("/proc/mounts").unwrap_or_default().lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let [dev, mount, fs, options, ..] = f[..] else { continue };
        if !dev.starts_with("/dev/") || dev.starts_with("/dev/loop") || ["squashfs", "iso9660", "udf"].contains(&fs) || seen.contains(&dev.to_string()) {
            continue;
        }
        let mount = mount.replace("\\040", " ");
        let Ok(c) = std::ffi::CString::new(mount.clone()) else { continue };
        unsafe {
            let mut s: libc::statvfs = std::mem::zeroed();
            if libc::statvfs(c.as_ptr(), &mut s) != 0 || s.f_blocks == 0 {
                continue;
            }
            seen.push(dev.to_string());
            let unit = s.f_frsize as f64;
            // "Total" leaves out root's reserve so that a full disk reads 0 %.
            let total = (s.f_blocks - s.f_bfree + s.f_bavail) as f64 * unit;
            let read_only = options.split(',').any(|o| o == "ro");
            out.push(Volume { name: mount, total, free: s.f_bavail as f64 * unit, read_only });
        }
    }
    out
}

pub fn reboot_pending() -> Option<Vec<String>> {
    Some(if Path::new("/var/run/reboot-required").exists() { vec!["system updates".into()] } else { vec![] })
}

pub fn battery() -> Option<Battery> {
    let mut charge: Vec<f64> = vec![];
    let mut mains = None;
    let mut discharging = false;
    for e in fs::read_dir("/sys/class/power_supply").ok()?.flatten() {
        let p = e.path();
        match read(p.join("type")).as_deref() {
            // "Device" scope is a wireless mouse or similar.
            Some("Battery") | Some("UPS") if read(p.join("scope")).as_deref() != Some("Device") => {
                charge.extend(read(p.join("capacity")).and_then(|s| s.parse::<f64>().ok()));
                discharging |= read(p.join("status")).as_deref() == Some("Discharging");
            }
            Some("Mains") => mains = Some(mains.unwrap_or(false) || read(p.join("online")).as_deref() == Some("1")),
            _ => {}
        }
    }
    if charge.is_empty() {
        return None;
    }
    // Several batteries work together, so only the total counts.
    let percent = Some(charge.iter().sum::<f64>() / charge.len() as f64);
    Some(Battery { on_battery: discharging && mains != Some(true), percent })
}

pub fn processes() -> Option<Vec<String>> {
    let mut v = vec![];
    for e in fs::read_dir("/proc").ok()?.flatten() {
        if e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            v.extend(read(e.path().join("comm")));
            // comm is cut at 15 characters; the program path is not.
            v.extend(fs::read_link(e.path().join("exe")).ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned())));
        }
    }
    Some(v)
}

pub fn service_running(name: &str) -> Result<bool, String> {
    let out = crate::util::run(Command::new("systemctl").args(["is-active", "--", name]), Duration::from_secs(10))?;
    Ok(out.trim() == "active")
}

pub fn antivirus() -> Protection {
    Protection::default()
}

pub fn gateway() -> Option<(String, bool)> {
    let text = read("/proc/net/route")?;
    let hop = text.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.get(1) == Some(&"00000000") && f.get(2) != Some(&"00000000")).then(|| u32::from_str_radix(f[2], 16).ok()).flatten()
    })?;
    let ip = std::net::Ipv4Addr::from(hop.to_ne_bytes()).to_string();
    let out = crate::util::run(Command::new("ping").args(["-c", "2", "-W", "2", &ip]), Duration::from_secs(8)).unwrap_or_default();
    Some((ip, out.contains("bytes from")))
}

fn mode(path: &Path, bits: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(bits));
}

pub fn restrict_to_admins(path: &Path) {
    mode(path, 0o600);
}

pub fn owned_by_admins(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).is_ok_and(|m| m.uid() == 0)
}

pub fn secure_data_dir(dir: &Path) {
    mode(dir, 0o755);
}

pub fn run_elevated(_args: &str) -> bool {
    false
}

pub fn echo(on: bool) {
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(0, &mut t) == 0 {
            t.c_lflag = if on { t.c_lflag | libc::ECHO } else { t.c_lflag & !libc::ECHO };
            libc::tcsetattr(0, libc::TCSANOW, &t);
        }
    }
}

pub fn open_browser(_url: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processors_are_counted_by_socket() {
        let one = |id: u32| format!("processor\t: 0\nmodel name\t: Some CPU\nphysical id\t: {id}\ncpu cores\t: 2\n");
        let all = parse_cpuinfo(&[one(0), one(0), one(1), one(1)].join("\n"));
        assert_eq!(all, vec![Cpu { name: "Some CPU".into(), cores: 2, threads: 2 }; 2]);
    }
}
