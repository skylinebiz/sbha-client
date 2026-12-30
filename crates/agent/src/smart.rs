//! Hard disk health: finding and running smartctl, reading its JSON output and
//! turning it into a transparent health percentage.

use crate::config::DiskHealth;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmartData {
    pub model: String,
    pub serial: String,
    pub kind: String,
    pub size_gb: Option<f64>,
    pub passed: Option<bool>,
    pub critical_warning: Option<u64>,
    pub pending: Option<u64>,
    pub offline_uncorrectable: Option<u64>,
    pub reallocated: Option<u64>,
    pub reallocation_events: Option<u64>,
    pub seek_errors: Option<u64>,
    pub spin_retries: Option<u64>,
    pub reported_uncorrectable: Option<u64>,
    pub media_errors: Option<u64>,
    pub spare_percent: Option<u64>,
    pub spare_threshold: Option<u64>,
    pub wear_percent: Option<u64>,
    pub temperature_c: Option<f64>,
    pub power_on_hours: Option<u64>,
    /// Entries that point to a real disk fault.
    pub error_log: Option<u64>,
    /// NVMe lifetime counter, which also counts harmless rejected commands.
    pub error_log_total: Option<u64>,
    pub crc_errors: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub points: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiskReport {
    /// Set when the serial number alone does not tell disks apart.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub own_key: String,
    pub index: usize,
    pub device: String,
    /// Drive letters or mount points on this disk.
    #[serde(default)]
    pub drives: Vec<String>,
    #[serde(flatten)]
    pub data: SmartData,
    /// None when the disk does not reveal usable health data.
    pub health_percent: Option<f64>,
    pub findings: Vec<Finding>,
    #[serde(default)]
    pub notes: Vec<String>,
    pub growth: Vec<String>,
    pub life_estimate: Option<String>,
    pub note: String,
}

fn int(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.0) as u64))
}

/// Many vendors pack several counters into one 48-bit raw value; smartctl's
/// decoded string starts with the real count ("12 (0 3)"), so prefer that.
fn raw_count(attr: &Value) -> Option<u64> {
    let text = attr["raw"]["string"].as_str().unwrap_or("");
    let digits: String = text.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok().or_else(|| int(&attr["raw"]["value"]))
}

/// NVMe drives log every command they reject, and Windows routinely sends
/// optional ones. Only media errors (status type 2) and internal/data transfer
/// errors (type 0, codes 4 and 6) say something about the disk.
fn is_real_nvme_error(entry: &Value) -> bool {
    let s = &entry["status_field"];
    match s["status_code_type"].as_u64() {
        Some(2) => true,
        Some(0) => matches!(s["status_code"].as_u64(), Some(4) | Some(6)),
        _ => false,
    }
}

pub fn parse(j: &Value) -> SmartData {
    let mut d = SmartData {
        model: j["model_name"].as_str().or(j["scsi_model_name"].as_str()).unwrap_or("").trim().to_string(),
        serial: j["serial_number"].as_str().unwrap_or("").trim().to_string(),
        size_gb: j["user_capacity"]["bytes"].as_f64().map(|b| b / 1e9),
        passed: j["smart_status"]["passed"].as_bool(),
        temperature_c: j["temperature"]["current"].as_f64().filter(|t| *t > 0.0 && *t < 150.0),
        power_on_hours: int(&j["power_on_time"]["hours"]),
        wear_percent: int(&j["endurance_used"]["current_percent"]),
        ..Default::default()
    };
    let nvme = &j["nvme_smart_health_information_log"];
    if nvme.is_object() {
        d.kind = "NVMe".into();
        d.critical_warning = int(&nvme["critical_warning"]);
        d.media_errors = int(&nvme["media_errors"]);
        d.spare_percent = int(&nvme["available_spare"]);
        d.spare_threshold = int(&nvme["available_spare_threshold"]);
        d.wear_percent = int(&nvme["percentage_used"]).or(d.wear_percent);
        d.error_log_total = int(&nvme["num_err_log_entries"]);
        d.error_log = j["nvme_error_information_log"]["table"]
            .as_array()
            .map(|t| t.iter().filter(|e| is_real_nvme_error(e)).count() as u64);
        return d;
    }
    d.kind = match j["rotation_rate"].as_u64() {
        Some(0) => "SSD",
        Some(_) => "HDD",
        None if j["device"]["protocol"] == "NVMe" => "NVMe",
        None => "Disk",
    }
    .into();
    if let Some(table) = j["ata_smart_attributes"]["table"].as_array() {
        let get = |id: u64| table.iter().find(|a| a["id"].as_u64() == Some(id)).and_then(raw_count);
        d.reallocated = get(5);
        d.reallocation_events = get(196);
        d.spin_retries = get(10);
        // Seagate counts seeks in the lower 32 bits and errors above them.
        let seagate = d.model.starts_with("ST") || d.model.to_ascii_lowercase().contains("seagate");
        let seek = table.iter().find(|a| a["id"].as_u64() == Some(7)).and_then(|a| int(&a["raw"]["value"]));
        d.seek_errors = seek.map(|n| if seagate { n >> 32 } else { n });
        d.reported_uncorrectable = get(187);
        d.pending = get(197);
        d.offline_uncorrectable = get(198);
        d.crc_errors = get(199);
        if d.wear_percent.is_none() && d.kind != "HDD" {
            // These attributes count down from 100 as the SSD wears.
            const LIFE: [&str; 6] = ["Media_Wearout_Indicator", "Wear_Leveling_Count", "SSD_Life_Left", "Percent_Lifetime_Remain", "Remaining_Lifetime_Perc", "Percent_Life_Remaining"];
            d.wear_percent = table
                .iter()
                .find(|a| a["name"].as_str().is_some_and(|n| LIFE.contains(&n)))
                .and_then(|a| a["value"].as_u64())
                .filter(|v| *v <= 100)
                .map(|v| 100 - v);
        }
    }
    let log = &j["ata_smart_error_log"];
    d.error_log = int(&log["extended"]["count"]).or_else(|| int(&log["summary"]["count"]));
    if j["device"]["protocol"] == "SCSI" {
        d.reallocated = int(&j["scsi_grown_defect_list"]);
        let sum: u64 = ["read", "write", "verify"].iter().filter_map(|k| int(&j["scsi_error_counter_log"][k]["total_uncorrected_errors"])).sum();
        if j["scsi_error_counter_log"].is_object() {
            d.reported_uncorrectable = Some(sum);
        }
    }
    d
}

impl SmartData {
    pub fn usable(&self) -> bool {
        self.passed.is_some() || self.reallocated.is_some() || self.critical_warning.is_some() || self.pending.is_some()
    }
}

/// (name, weight per unit, limit) as published by Hard Disk Sentinel for its
/// "Analyse data field" method: https://www.hdsentinel.com/help/en/52_cond.html
struct Weights {
    reallocated: (f64, f64),
    seek_errors: (f64, f64),
    spin_retries: (f64, f64),
    reallocation_events: (f64, f64),
    pending: (f64, f64),
    offline: (f64, f64),
}

const DEFAULT: Weights = Weights {
    reallocated: (1.0, 70.0),
    seek_errors: (0.5, 20.0),
    spin_retries: (3.0, 60.0),
    reallocation_events: (0.6, 30.0),
    pending: (0.6, 48.0),
    offline: (1.0, 70.0),
};

const STRICT: Weights = Weights {
    reallocated: (6.0, 60.0),
    seek_errors: (2.0, 20.0),
    spin_retries: (6.0, 40.0),
    reallocation_events: (4.0, 30.0),
    pending: (4.0, 30.0),
    offline: (6.0, 60.0),
};

/// NVMe warning bits that mean the disk itself is failing. Bit 1 is only
/// temperature, which has its own check.
const FATAL_WARNINGS: u64 = !0b10;

/// Health the way Hard Disk Sentinel calculates it: each problem leaves a
/// remaining percentage, and these are multiplied. For SSDs the starting point
/// is the remaining write life. Every reduction is returned with its reason.
pub fn score(d: &SmartData, cfg: &DiskHealth) -> (f64, Vec<Finding>) {
    let failed = |text: String| (0.0, vec![Finding { points: 100.0, text }]);
    if let Some(w) = d.critical_warning.filter(|w| w & FATAL_WARNINGS != 0) {
        return failed(format!("the disk itself reports a critical warning: {}", critical_warning_text(w)));
    }
    // An NVMe disk also reports FAILED when it is merely too hot.
    if d.passed == Some(false) && d.critical_warning.unwrap_or(0) == 0 {
        return failed("the disk itself reports SMART status FAILED".into());
    }
    let mut out: Vec<Finding> = vec![];
    let life = d.wear_percent.map(|w| 100u64.saturating_sub(w));
    let mut health = match (life, d.spare_percent.map(|s| s.min(100))) {
        // The lower of remaining life and remaining spare area.
        (Some(l), Some(s)) if s < l => {
            out.push(Finding { points: (100 - s) as f64, text: format!("{s}% of the spare area is left") });
            s as f64
        }
        (Some(l), _) => {
            if l < 100 {
                out.push(Finding { points: (100 - l) as f64, text: format!("{}% of rated write life used", d.wear_percent.unwrap_or(0)) });
            }
            l as f64
        }
        (None, s) => s.unwrap_or(100) as f64,
    };
    let w = if cfg.strict { &STRICT } else { &DEFAULT };
    let mut problem = |count: Option<u64>, (weight, limit): (f64, f64), name: &str| {
        // Only the lower 16 bits are a count; vendors store other data above.
        let n = count.unwrap_or(0) & 0xFFFF;
        if n > 0 {
            let loss = (n as f64 * weight).min(limit);
            health *= (100.0 - loss) / 100.0;
            out.push(Finding { points: loss, text: format!("{n} {name}") });
        }
    };
    problem(d.reallocated, w.reallocated, "reallocated sectors");
    problem(d.seek_errors, w.seek_errors, "seek errors");
    problem(d.spin_retries, w.spin_retries, "spin retries");
    problem(d.reallocation_events, w.reallocation_events, "reallocation events");
    problem(d.pending, w.pending, "pending sectors");
    problem(d.offline_uncorrectable, w.offline, "offline-uncorrectable sectors");
    // Hard Disk Sentinel does not publish a weight for this NVMe counter. It
    // means data that could not be read, so it is treated like the line above.
    problem(d.media_errors.map(|n| n.min(0xFFFF)), w.offline, "media/data-integrity errors");
    // Rounded down, so that even one bad sector shows.
    ((health + 1e-6).floor(), out)
}

/// Worth knowing, but not part of the health percentage.
pub fn notes(d: &SmartData) -> Vec<String> {
    let mut v = vec![];
    let mut add = |n: Option<u64>, text: &str| {
        if let Some(n) = n.filter(|n| *n > 0) {
            v.push(format!("{n} {text}"));
        }
    };
    add(d.reported_uncorrectable, "reported uncorrectable errors");
    add(d.error_log, "disk error-log entries");
    add(d.crc_errors, "UDMA CRC errors (usually the cable)");
    v
}

fn critical_warning_text(w: u64) -> String {
    let names = ["spare space low", "temperature limit", "reliability degraded", "read-only mode", "backup power failed", "persistent memory unreliable"];
    let v: Vec<_> = names.iter().enumerate().filter(|(i, _)| w & (1 << i) != 0).map(|(_, n)| *n).collect();
    if v.is_empty() { "unknown reason".into() } else { v.join(", ") }
}

/// Straight-line estimate from wear so far. Hard disks give no usable basis.
pub fn life_estimate(d: &SmartData) -> Option<String> {
    let (used, hours) = (d.wear_percent?, d.power_on_hours?);
    if used >= 100 {
        return Some("rated write life used up (estimate)".into());
    }
    if used == 0 || hours < 500 {
        return None;
    }
    let left = hours as f64 * (100 - used) as f64 / used as f64;
    let years = left / 8766.0;
    Some(if years >= 10.0 {
        "more than 10 years of powered-on time at the present write rate (estimate)".into()
    } else if years >= 1.0 {
        format!("about {years:.1} years of powered-on time at the present write rate (estimate)")
    } else {
        format!("about {:.0} days of powered-on time at the present write rate (estimate)", left / 24.0)
    })
}

// ---------------------------------------------------------------- smartctl

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Smartctl {
    pub path: String,
    pub version: String,
}

fn exe_name() -> &'static str {
    if cfg!(windows) { "smartctl.exe" } else { "smartctl" }
}

/// Places to look, best first: configured, bundled, beside the agent, a normal
/// smartmontools installation, then PATH.
pub fn candidates(configured: &str, exe_dir: &Path, program_files: &[PathBuf], path_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let name = exe_name();
    let mut v = vec![];
    if !configured.trim().is_empty() {
        v.push(PathBuf::from(configured.trim()));
    }
    v.push(exe_dir.join("tools").join(name));
    v.push(exe_dir.join(name));
    v.extend(program_files.iter().map(|p| p.join("smartmontools").join("bin").join(name)));
    v.extend(path_dirs.iter().map(|p| p.join(name)));
    v
}

pub fn discover(configured: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let pf: Vec<PathBuf> = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
    let path: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).filter(|d| d.is_absolute()).collect()).unwrap_or_default();
    candidates(configured, exe.parent()?, &pf, &path).into_iter().find(|p| p.is_file())
}

/// "smartctl 7.5 2025-04-30 r5714 [...]" -> "7.5 r5714"
pub fn parse_version(text: &str) -> Option<String> {
    let line = text.lines().find(|l| l.starts_with("smartctl "))?;
    let mut words = line.split_whitespace().skip(1);
    let version = words.next()?;
    if !version.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let rev = words.find(|w| w.len() > 1 && w.starts_with('r') && w[1..].chars().all(|c| c.is_ascii_digit()));
    Some(match rev {
        Some(r) => format!("{version} {r}"),
        None => version.to_string(),
    })
}

pub fn identify(configured: &str) -> Option<Smartctl> {
    let path = discover(configured)?;
    let out = crate::util::run(Command::new(&path).arg("-V"), Duration::from_secs(15)).unwrap_or_default();
    Some(Smartctl { path: path.display().to_string(), version: parse_version(&out).unwrap_or_else(|| "unknown".into()) })
}

fn run_json(path: &str, args: &[&str]) -> Result<Value, String> {
    let text = crate::util::run(Command::new(path).args(args), Duration::from_secs(45))?;
    serde_json::from_str(&text).map_err(|_| "smartctl gave no readable answer".to_string())
}

impl DiskReport {
    /// "Disk0 SAMSUNG MZVLQ512HALU-000H1 C:", so that nobody pulls the wrong disk.
    pub fn title(&self) -> String {
        let model = if self.data.model.is_empty() { "unknown model" } else { &self.data.model };
        let mut s = format!("Disk{} {model}", self.index);
        for d in self.drives.iter().take(6) {
            s += &format!(" {d}");
        }
        s
    }

    /// "NVMe SSD, 512GB, serial XYZ"
    pub fn details(&self) -> String {
        let kind = if self.data.kind == "NVMe" { "NVMe SSD" } else { &self.data.kind };
        let size = self.data.size_gb.map(|g| format!("{g:.0}GB")).unwrap_or_default();
        let serial = if self.data.serial.is_empty() { "serial unknown".into() } else { format!("serial {}", self.data.serial) };
        [kind, &size, &serial].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ")
    }

    /// Names this disk in check ids, own limits and remembered counters.
    pub fn key(&self) -> &str {
        [&self.own_key, &self.data.serial, &self.device].into_iter().find(|s| !s.is_empty()).map_or("", |s| s)
    }
}

/// One disk can be reachable under two names. But some USB docks give every
/// disk the same serial number; those are different disks.
fn add_disk(out: &mut Vec<DiskReport>, mut new: DiskReport) {
    let d = &new.data;
    let twins: Vec<&DiskReport> = out.iter().filter(|r| !d.serial.is_empty() && r.data.serial == d.serial).collect();
    let same = |r: &DiskReport| (&r.data.model, r.data.size_gb, r.data.power_on_hours) == (&d.model, d.size_gb, d.power_on_hours);
    if twins.iter().any(|r| same(r)) {
        return;
    }
    if !twins.is_empty() {
        new.own_key = format!("{}@{}", d.serial, new.device);
    }
    new.drives = crate::platform::drives_of(&new.device);
    out.push(new);
}

pub fn read_disks(tool: &Smartctl, cfg: &DiskHealth) -> Result<Vec<DiskReport>, String> {
    let scan = run_json(&tool.path, &["--scan", "-j"])?;
    let mut out: Vec<DiskReport> = vec![];
    for dev in scan["devices"].as_array().into_iter().flatten() {
        let (Some(name), kind) = (dev["name"].as_str(), dev["type"].as_str().unwrap_or("auto")) else { continue };
        let index = out.len();
        let report = match run_json(&tool.path, &["-a", "-l", "devstat", "-j", "-d", kind, name]) {
            Ok(j) => {
                let mut r = report(index, name, &j, cfg);
                if r.health_percent.is_none() {
                    let msg = j["smartctl"]["messages"].as_array().and_then(|m| m.first()).and_then(|m| m["string"].as_str());
                    r.note = msg.unwrap_or("this disk does not provide health data").to_string();
                }
                r
            }
            Err(e) => DiskReport { note: e, ..report(index, name, &Value::Null, cfg) },
        };
        add_disk(&mut out, report);
    }
    Ok(out)
}

pub fn report(index: usize, device: &str, j: &Value, cfg: &DiskHealth) -> DiskReport {
    let data = parse(j);
    let (health, findings) = if data.usable() {
        let (h, f) = score(&data, cfg);
        (Some(h), f)
    } else {
        (None, vec![])
    };
    DiskReport {
        own_key: String::new(),
        index,
        device: device.into(),
        drives: vec![],
        life_estimate: life_estimate(&data),
        notes: notes(&data),
        data,
        health_percent: health,
        findings,
        growth: vec![],
        note: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> DiskReport {
        let path = format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
        let j: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        report(0, "/dev/sda", &j, &DiskHealth::default())
    }

    fn strict() -> DiskHealth {
        DiskHealth { strict: true, ..Default::default() }
    }

    #[test]
    fn matches_the_examples_published_by_hard_disk_sentinel() {
        let mut d = SmartData { reallocated: Some(2), ..Default::default() };
        assert_eq!(score(&d, &DiskHealth::default()).0, 98.0);
        d.pending = Some(5);
        assert_eq!(score(&d, &DiskHealth::default()).0, 95.0);
        assert_eq!(score(&d, &strict()).0, 70.0);
        let d = SmartData { offline_uncorrectable: Some(0x200), ..Default::default() };
        assert_eq!(score(&d, &DiskHealth::default()).0, 30.0);
    }

    #[test]
    fn ssd_health_is_the_remaining_write_life() {
        // Reading of a real Samsung MZVLQ512HALU, where Hard Disk Sentinel shows 69 %.
        let d = SmartData { passed: Some(true), critical_warning: Some(0), wear_percent: Some(31), spare_percent: Some(100), spare_threshold: Some(5), media_errors: Some(0), temperature_c: Some(56.0), ..Default::default() };
        let (h, f) = score(&d, &DiskHealth::default());
        assert_eq!((h, f.len()), (69.0, 1));
        assert_eq!(score(&SmartData { spare_percent: Some(40), ..d.clone() }, &DiskHealth::default()).0, 40.0);
        assert_eq!(score(&SmartData { wear_percent: Some(255), ..d.clone() }, &DiskHealth::default()).0, 0.0);
        assert_eq!(score(&SmartData { reallocated: Some(10), ..d }, &DiskHealth::default()).0, 62.0);
    }

    #[test]
    fn healthy_hdd_scores_100() {
        let r = fixture("hdd_healthy");
        assert_eq!(r.health_percent, Some(100.0));
        assert!(r.findings.is_empty());
        assert_eq!(r.data.kind, "HDD");
        assert_eq!(r.data.temperature_c, Some(36.0));
    }

    #[test]
    fn hdd_with_bad_sectors_explains_every_reduction() {
        let r = fixture("hdd_dying");
        assert_eq!((r.data.reallocated, r.data.pending, r.data.offline_uncorrectable), (Some(12), Some(4), Some(2)));
        assert_eq!(r.health_percent, Some(84.0)); // 88 % x 97.6 % x 98 %
        assert_eq!(r.findings.len(), 3);
        assert_eq!(score(&r.data, &strict()).0, 29.0); // 40 % x 84 % x 88 %
    }

    #[test]
    fn failures_reported_by_the_disk_score_0() {
        assert_eq!(fixture("hdd_failed").health_percent, Some(0.0));
        assert_eq!(fixture("nvme_critical").health_percent, Some(0.0));
        let hot = SmartData { passed: Some(false), critical_warning: Some(2), ..Default::default() };
        assert_eq!(score(&hot, &DiskHealth::default()).0, 100.0, "heat alone is not a failed disk");
    }

    #[test]
    fn worn_nvme_with_media_errors() {
        assert_eq!(fixture("nvme_worn").health_percent, Some(3.0)); // 4 % x 98 %
    }

    #[test]
    fn harmless_nvme_log_entries_do_not_lower_health() {
        let r = fixture("nvme_benign_log");
        assert_eq!(r.data.error_log_total, Some(108_368));
        assert_eq!(r.health_percent, Some(97.0)); // only the 3 % wear
        assert_eq!(r.notes, ["1 disk error-log entries"]);
    }

    #[test]
    fn reductions_are_limited_and_only_16_bits_count() {
        let s = |d: SmartData| score(&d, &DiskHealth::default()).0;
        assert_eq!(s(SmartData { pending: Some(60000), ..Default::default() }), 52.0);
        assert_eq!(s(SmartData { media_errors: Some(1 << 20), ..Default::default() }), 30.0);
        assert_eq!(s(SmartData { spin_retries: Some(0x5_0000), ..Default::default() }), 100.0);
        assert_eq!(s(SmartData { crc_errors: Some(999), reported_uncorrectable: Some(9), temperature_c: Some(70.0), ..Default::default() }), 100.0);
    }

    #[test]
    fn seagate_seek_counter_is_not_mistaken_for_errors() {
        let j = |model: &str, raw: u64| serde_json::json!({"model_name": model, "ata_smart_attributes": {"table": [{"id": 7, "raw": {"value": raw, "string": raw.to_string()}}]}});
        assert_eq!(parse(&j("ST1000DM010-2EP102", 123_456_789)).seek_errors, Some(0));
        assert_eq!(parse(&j("ST1000DM010-2EP102", (3 << 32) + 77)).seek_errors, Some(3));
        assert_eq!(parse(&j("WDC WD10EZEX", 4)).seek_errors, Some(4));
    }

    #[test]
    fn unreadable_disk_is_unknown_not_bad() {
        assert_eq!(report(0, "x", &serde_json::json!({}), &DiskHealth::default()).health_percent, None);
    }

    #[test]
    fn packed_raw_values_use_the_decoded_count() {
        let a = serde_json::json!({"raw": {"value": 12884901891u64, "string": "3 (0 3)"}});
        assert_eq!(raw_count(&a), Some(3));
    }

    #[test]
    fn discovery_order() {
        let dir = std::env::temp_dir().join(format!("sbha-disc-{}", std::process::id()));
        let exe = dir.join("app");
        let v = candidates("custom", &exe, &[dir.join("pf")], &[dir.join("p1")]);
        let n = exe_name();
        assert_eq!(v, [PathBuf::from("custom"), exe.join("tools").join(n), exe.join(n), dir.join("pf").join("smartmontools").join("bin").join(n), dir.join("p1").join(n)]);
        assert_eq!(candidates("  ", &exe, &[], &[])[0], exe.join("tools").join(n));
    }

    #[test]
    fn version_parsing() {
        assert_eq!(parse_version("smartctl 7.5 2025-04-30 r5714 [x86_64-w64-mingw32-w11-b26300] (AppVeyor)\nCopyright").as_deref(), Some("7.5 r5714"));
        assert_eq!(parse_version("smartctl 7.2 2020-12-30 [x86_64-linux]").as_deref(), Some("7.2"));
        assert_eq!(parse_version("not it"), None);
    }

    #[test]
    fn life_estimate_is_labelled() {
        let d = SmartData { wear_percent: Some(50), power_on_hours: Some(17532), ..Default::default() };
        assert_eq!(life_estimate(&d).unwrap(), "about 2.0 years of powered-on time at the present write rate (estimate)");
        assert_eq!(life_estimate(&SmartData::default()), None);
    }

    #[test]
    fn disks_with_the_same_serial_number() {
        let cfg = DiskHealth::default();
        let disk = |device: &str, model: &str, hours: u64| {
            let j = serde_json::json!({"model_name": model, "serial_number": "0123456789", "power_on_time": {"hours": hours}, "user_capacity": {"bytes": 1_000_000_000_000u64}});
            report(0, device, &j, &cfg)
        };
        let mut out = vec![];
        add_disk(&mut out, disk("/dev/sda", "X", 100));
        add_disk(&mut out, disk("/dev/csmi0,0", "X", 100)); // the same disk again
        add_disk(&mut out, disk("/dev/sdb", "X", 7)); // another disk in the same dock
        assert_eq!(out.iter().map(|d| d.key()).collect::<Vec<_>>(), ["0123456789", "0123456789@/dev/sdb"]);
    }
}
