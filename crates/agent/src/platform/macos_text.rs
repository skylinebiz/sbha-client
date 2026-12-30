//! Pure text parsing for macOS, so that it can be tested without a Mac.

use super::Cpu;
use crate::checks::Battery;

pub fn processors(brand: &str, packages: &str, cores: &str, threads: &str) -> Vec<Cpu> {
    let n = |s: &str| s.trim().parse::<u32>().unwrap_or(0);
    let sockets = n(packages).max(1);
    vec![Cpu { name: brand.trim().into(), cores: n(cores) / sockets, threads: n(threads) / sockets }; sockets as usize]
}

/// "{ sec = 1700000000, usec = 0 } Tue Nov 14 ..."
pub fn boot_time(text: &str) -> Option<i64> {
    text.split("sec = ").nth(1)?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// The same sum as "Memory Used" in Apple's Activity Monitor: programs, the
/// system and compressed memory, but not the file cache.
pub fn memory_percent(vm_stat: &str, total_bytes: &str) -> Option<f64> {
    let page: f64 = vm_stat.split("page size of ").nth(1)?.split(' ').next()?.parse().ok()?;
    let get = |k: &str| vm_stat.lines().find_map(|l| l.strip_prefix(k)?.trim().trim_end_matches('.').parse::<f64>().ok());
    let used = get("Anonymous pages:")? - get("Pages purgeable:").unwrap_or(0.0) + get("Pages wired down:")? + get("Pages occupied by compressor:").unwrap_or(0.0);
    let total: f64 = total_bytes.trim().parse().ok().filter(|t| *t > 0.0)?;
    Some((used * page / total * 100.0).clamp(0.0, 100.0))
}

pub fn battery(pmset: &str) -> Option<Battery> {
    let charge: Vec<f64> = pmset
        .lines()
        .filter(|l| l.trim_start().starts_with('-') && !l.contains("present: false"))
        .filter_map(|l| l.split('%').next()?.rsplit(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .collect();
    if charge.is_empty() {
        return None;
    }
    let mains = pmset.contains("'AC Power'");
    Some(Battery { on_battery: !mains, percent: Some(charge.iter().sum::<f64>() / charge.len() as f64) })
}

pub fn process_names(ps: &str) -> Vec<String> {
    ps.lines().filter_map(|l| Some(l.trim().rsplit('/').next()?.to_string())).filter(|n| !n.is_empty()).collect()
}

pub fn gateway(route: &str) -> Option<String> {
    let g = route.lines().find_map(|l| l.trim().strip_prefix("gateway: "))?.trim();
    g.parse::<std::net::Ipv4Addr>().is_ok().then(|| g.to_string())
}

/// The physical disk below each APFS container: "disk3" -> "disk0".
pub fn containers(apfs_list: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    let mut now = String::new();
    for l in apfs_list.lines() {
        let word = |k: &str| l.split(k).nth(1).and_then(|r| r.split_whitespace().next()).map(String::from);
        if let Some(c) = word("+-- Container ") {
            now = c;
        } else if let Some(p) = word("Physical Store ").filter(|_| !now.is_empty()) {
            out.push((now.clone(), whole(&p).into()));
        }
    }
    out
}

/// "disk3s1s1" -> "disk3"
pub fn whole(part: &str) -> &str {
    let digits = part.strip_prefix("disk").map_or(0, |r| r.bytes().take_while(|b| b.is_ascii_digit()).count());
    if digits == 0 { part } else { &part[..4 + digits] }
}

/// Which mounted volumes concern people, and under which name. The system
/// volume is sealed; its free space and state are those of the data volume.
pub fn volume_name(mount: &str, dev: &str, read_only: bool) -> Option<String> {
    if !dev.starts_with("/dev/") {
        return None;
    }
    match mount {
        "/System/Volumes/Data" => Some("/".into()),
        // Before macOS 10.15 there was one volume, which can be written to.
        "/" => (!read_only).then(|| "/".into()),
        // Opened disk images and Windows (NTFS) disks are always read-only.
        m => (m.starts_with("/Volumes/") && !m.starts_with("/Volumes/.") && !read_only).then(|| m.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processor_and_start() {
        assert_eq!(processors("Apple M2\n", "1\n", "8\n", "8\n"), vec![Cpu { name: "Apple M2".into(), cores: 8, threads: 8 }]);
        assert_eq!(processors("Intel(R) Xeon(R)", "2", "12", "24"), vec![Cpu { name: "Intel(R) Xeon(R)".into(), cores: 6, threads: 12 }; 2]);
        assert_eq!(boot_time("{ sec = 1700000000, usec = 12 } Tue Nov 14 22:13:20 2023"), Some(1_700_000_000));
    }

    #[test]
    fn memory() {
        let t = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free:                               10000.\nPages wired down:                         100000.\nPages purgeable:                           10000.\nAnonymous pages:                          200000.\nPages occupied by compressor:              34288.\n";
        assert_eq!(memory_percent(t, "17179869184\n").unwrap().round(), 31.0);
        assert!(memory_percent("", "1").is_none() && memory_percent(t, "").is_none());
    }

    #[test]
    fn batteries() {
        let b = battery("Now drawing from 'Battery Power'\n -InternalBattery-0 (id=4653155)\t85%; discharging; 4:31 remaining present: true\n").unwrap();
        assert!(b.on_battery && b.percent == Some(85.0));
        let b = battery("Now drawing from 'AC Power'\n -InternalBattery-0 (id=4653155)\t100%; charged; 0:00 remaining present: true\n").unwrap();
        assert!(!b.on_battery && b.percent == Some(100.0));
        assert!(battery("Now drawing from 'AC Power'\n").is_none());
    }

    #[test]
    fn network_and_programs() {
        assert_eq!(gateway("   route to: default\ndestination: default\n    gateway: 192.168.1.1\n  interface: en0\n").as_deref(), Some("192.168.1.1"));
        assert_eq!(gateway("    gateway: link#12\n"), None);
        assert_eq!(process_names("/sbin/launchd\n/Applications/My App.app/Contents/MacOS/My App\n"), ["launchd", "My App"]);
    }

    #[test]
    fn disks_and_volumes() {
        let t = "APFS Container (1 found)\n|\n+-- Container disk3 AAAA\n    ====\n    APFS Container Reference:     disk3\n    |\n    +-< Physical Store disk0s2 BBBB\n    |   ----\n";
        assert_eq!(containers(t), [("disk3".to_string(), "disk0".to_string())]);
        assert_eq!((whole("disk3s1s1"), whole("disk12"), whole("x")), ("disk3", "disk12", "x"));
        let v = |m, ro| volume_name(m, "/dev/disk3s1", ro);
        assert_eq!(v("/System/Volumes/Data", false).as_deref(), Some("/"));
        assert_eq!(v("/Volumes/Backup", false).as_deref(), Some("/Volumes/Backup"));
        for (m, ro) in [("/", true), ("/System/Volumes/VM", false), ("/Volumes/Installer", true), ("/Volumes/.timemachine/x", false)] {
            assert_eq!(v(m, ro), None, "{m}");
        }
        assert_eq!(volume_name("/dev", "devfs", false), None);
    }
}
