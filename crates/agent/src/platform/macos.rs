//! macOS. Asks Apple's own command line tools; `macos_text` reads the answers.

use super::{macos_text as text, Cpu, CpuTimes, Volume};
use crate::checks::{Battery, Protection};
use std::process::Command;
use std::time::Duration;

fn ask(program: &str, args: &[&str]) -> String {
    crate::util::run(Command::new(program).args(args), Duration::from_secs(10)).unwrap_or_default()
}

fn sysctl(name: &str) -> String {
    ask("/usr/sbin/sysctl", &["-n", name])
}

/// "macOS 15.1"
pub fn os_name() -> String {
    format!("macOS {}", ask("/usr/bin/sw_vers", &["-productVersion"]).trim()).trim().into()
}

pub fn processors() -> Vec<Cpu> {
    static ONCE: std::sync::OnceLock<Vec<Cpu>> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| text::processors(&sysctl("machdep.cpu.brand_string"), &sysctl("hw.packages"), &sysctl("hw.physicalcpu"), &sysctl("hw.logicalcpu"))).clone()
}

/// (device, mount point, read-only, total bytes, free bytes)
fn mounts() -> Vec<(String, String, bool, f64, f64)> {
    let mut out = vec![];
    unsafe {
        let count = libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT);
        if count <= 0 {
            return out;
        }
        let mut all: Vec<libc::statfs> = vec![std::mem::zeroed(); count as usize + 8];
        let size = (all.len() * std::mem::size_of::<libc::statfs>()) as libc::c_int;
        let n = libc::getfsstat(all.as_mut_ptr(), size, libc::MNT_NOWAIT).max(0) as usize;
        for s in &all[..n.min(all.len())] {
            let name = |p: &[libc::c_char]| std::ffi::CStr::from_ptr(p.as_ptr()).to_string_lossy().into_owned();
            let unit = s.f_bsize as f64;
            out.push((name(&s.f_mntfromname), name(&s.f_mntonname), s.f_flags & libc::MNT_RDONLY as u32 != 0, s.f_blocks as f64 * unit, s.f_bavail as f64 * unit));
        }
    }
    out
}

pub fn volumes() -> Vec<Volume> {
    mounts().into_iter().filter(|m| m.3 > 0.0).filter_map(|(dev, mount, read_only, total, free)| Some(Volume { name: text::volume_name(&mount, &dev, read_only)?, total, free, read_only })).collect()
}

/// Volumes on a disk such as /dev/disk0, also those inside its APFS container.
pub fn drives_of(device: &str) -> Vec<String> {
    let Some(disk) = device.strip_prefix("/dev/").map(|d| text::whole(d.trim_start_matches('r')).to_string()) else { return vec![] };
    let inside = text::containers(&ask("/usr/sbin/diskutil", &["apfs", "list"]));
    let mut out = vec![];
    for (dev, mount, read_only, ..) in mounts() {
        let Some(name) = text::volume_name(&mount, &dev, read_only) else { continue };
        let on = text::whole(dev.trim_start_matches("/dev/")).to_string();
        if (on == disk || inside.contains(&(on, disk.clone()))) && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

pub fn uptime_seconds() -> i64 {
    text::boot_time(&sysctl("kern.boottime")).map_or(0, |b| (crate::util::now() - b).max(0))
}

pub fn cpu_times() -> Option<CpuTimes> {
    unsafe {
        let mut load: libc::host_cpu_load_info = std::mem::zeroed();
        let mut count = (std::mem::size_of::<libc::host_cpu_load_info>() / 4) as libc::mach_msg_type_number_t;
        #[allow(deprecated)] // libc only recommends another crate
        let host = libc::mach_host_self();
        if libc::host_statistics64(host, libc::HOST_CPU_LOAD_INFO, (&mut load as *mut libc::host_cpu_load_info).cast(), &mut count) != 0 {
            return None;
        }
        let total: u64 = load.cpu_ticks.iter().map(|t| *t as u64).sum();
        Some(CpuTimes { busy: total - load.cpu_ticks[libc::CPU_STATE_IDLE as usize] as u64, total })
    }
}

pub fn memory_percent() -> Option<f64> {
    text::memory_percent(&ask("/usr/bin/vm_stat", &[]), &sysctl("hw.memsize"))
}

/// macOS makes its swap larger when needed, so a percentage says nothing.
pub fn swap_percent() -> Option<f64> {
    Some(-1.0)
}

pub fn system_temperatures() -> Vec<(String, f64)> {
    vec![]
}

pub fn reboot_pending() -> Option<Vec<String>> {
    None
}

pub fn battery() -> Option<Battery> {
    text::battery(&ask("/usr/bin/pmset", &["-g", "batt"]))
}

pub fn processes() -> Option<Vec<String>> {
    let names = text::process_names(&ask("/bin/ps", &["-axo", "comm="]));
    (!names.is_empty()).then_some(names)
}

/// Names of launchd services, for example com.example.backup.
pub fn service_running(name: &str) -> Result<bool, String> {
    let out = crate::util::run(Command::new("/bin/launchctl").arg("print").arg(format!("system/{name}")), Duration::from_secs(10))?;
    Ok(out.lines().any(|l| l.trim() == "state = running"))
}

pub fn antivirus() -> Protection {
    Protection::default()
}

pub fn gateway() -> Option<(String, bool)> {
    let ip = text::gateway(&ask("/sbin/route", &["-n", "get", "default"]))?;
    let out = ask("/sbin/ping", &["-c", "2", "-W", "2000", &ip]);
    Some((ip, out.contains("bytes from")))
}
