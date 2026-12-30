//! All health checks. Each one produces `Check` rows; nothing here decides
//! about alerting (that is `engine`).

use crate::config::Config;
use crate::platform::{self, Volume};
use crate::smart::{self, DiskReport, Smartctl};
use crate::util::{duration, num};
use serde::{Deserialize, Serialize};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Status {
    Ok,
    Unknown,
    Warn,
    Critical,
}

impl Status {
    pub fn word(self) -> &'static str {
        match self {
            Status::Ok => "OK",
            Status::Unknown => "UNKNOWN",
            Status::Warn => "WARN",
            Status::Critical => "CRITICAL",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub id: String,
    pub group: String,
    pub label: String,
    pub status: Status,
    pub value: String,
    pub threshold: String,
}

pub const G_DISK: &str = "Hard disk health";
pub const G_SPACE: &str = "Disk space";
pub const G_SYSTEM: &str = "System";
pub const G_SERVICES: &str = "Services and backup";
pub const G_NETWORK: &str = "Network";

fn check(id: impl Into<String>, group: &str, label: impl Into<String>, status: Status, value: impl Into<String>, threshold: impl Into<String>) -> Check {
    Check { id: id.into(), group: group.into(), label: label.into(), status, value: value.into(), threshold: threshold.into() }
}

/// What the engine remembers between cycles and the checks need to know.
#[derive(Debug, Clone, Default)]
pub struct Context {
    pub now: i64,
    /// Average CPU use and the length of the measurement in seconds.
    pub cpu: Option<(f64, i64)>,
    pub memory: Option<f64>,
    /// Clock drift and when it was measured.
    pub drift: Option<(f64, i64)>,
    pub reboot_pending_since: Option<i64>,
    /// Times of unexpected reboots, and of the last start.
    pub reboots: Vec<i64>,
    pub kuma_url: String,
}

/// A drive as shown to people and sent to the central server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VolumeInfo {
    pub name: String,
    pub total_gb: f64,
    pub free_gb: f64,
    pub free_percent: f64,
    pub read_only: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Results {
    pub checks: Vec<Check>,
    pub disks: Vec<DiskReport>,
    pub smartctl: Option<Smartctl>,
    #[serde(default)]
    pub cpus: Vec<platform::Cpu>,
    #[serde(default)]
    pub volumes: Vec<VolumeInfo>,
    pub free_gb: Option<f64>,
    pub cpu: Option<f64>,
    pub memory: Option<f64>,
}

pub fn high(v: f64, warn: f64, crit: f64) -> Status {
    if v >= crit { Status::Critical } else if v >= warn { Status::Warn } else { Status::Ok }
}

pub fn low(v: f64, warn: f64, crit: f64) -> Status {
    if v < crit { Status::Critical } else if v < warn { Status::Warn } else { Status::Ok }
}

/// Slow groups (smartctl, antivirus, network) run side by side.
pub fn run_all(cfg: &Config, ctx: &Context) -> Results {
    let mut r = Results::default();
    let (disk, system, av, services, network, cpus) = std::thread::scope(|s| {
        let cpus = s.spawn(platform::processors);
        let disk = s.spawn(|| disk_health(cfg));
        let av = s.spawn(|| antivirus(cfg));
        let services = s.spawn(|| services(cfg));
        let network = s.spawn(|| network(cfg, ctx));
        let system = system(cfg, ctx);
        let crash = |g: &str, l: &str| vec![check(format!("internal:{l}"), g, l, Status::Unknown, "check stopped unexpectedly", "")];
        (
            disk.join().unwrap_or_else(|_| (None, vec![], crash(G_DISK, "Hard disk health"))),
            system,
            av.join().unwrap_or_else(|_| crash(G_SYSTEM, "Antivirus")),
            services.join().unwrap_or_else(|_| crash(G_SERVICES, "Services")),
            network.join().unwrap_or_else(|_| crash(G_NETWORK, "Network")),
            cpus.join().unwrap_or_default(),
        )
    });
    (r.smartctl, r.disks) = (disk.0, disk.1);
    r.cpus = cpus;
    r.checks = disk.2;
    let volumes = platform::volumes();
    if cfg.disk_free.enabled || cfg.volume_writable.enabled {
        r.checks.extend(space(cfg, &volumes));
    }
    r.volumes = volumes.iter().filter(|v| !excluded(cfg, v)).map(|v| VolumeInfo { name: v.name.clone(), total_gb: v.total_gb(), free_gb: v.free_gb(), free_percent: v.free_percent(), read_only: v.read_only }).collect();
    r.free_gb = volumes.iter().filter(|v| !excluded(cfg, v)).map(|v| v.free_gb()).min_by(f64::total_cmp);
    r.checks.extend(system);
    r.checks.extend(av);
    r.checks.extend(services);
    r.checks.extend(network);
    cfg.apply_limits(&mut r.checks);
    r.cpu = ctx.cpu.map(|c| c.0);
    r.memory = ctx.memory;
    r
}

// -------------------------------------------------------------- hard disks

fn disk_health(cfg: &Config) -> (Option<Smartctl>, Vec<DiskReport>, Vec<Check>) {
    let c = &cfg.disk_health;
    let tool = smart::identify(&c.smartctl_path);
    if !c.enabled && !c.temperature_enabled {
        return (tool, vec![], vec![]);
    }
    let missing = if c.smart_required { Status::Critical } else { Status::Unknown };
    let need = "smart_required";
    let Some(t) = &tool else {
        let row = check("disk_health", G_DISK, "Hard disk health", missing, "smartctl not found, disk health cannot be read", need);
        return (None, vec![], vec![row]);
    };
    match smart::read_disks(t, c) {
        Err(e) => (tool, vec![], vec![check("disk_health", G_DISK, "Hard disk health", missing, e, need)]),
        Ok(disks) => {
            let mut rows: Vec<Check> = disks.iter().flat_map(|d| judge_disk(cfg, d)).collect();
            if c.enabled && !disks.iter().any(|d| d.health_percent.is_some()) {
                let why = if disks.is_empty() { "no physical disk found" } else { "no disk provides health data" };
                rows.push(check("disk_health", G_DISK, "Hard disk health", missing, why, need));
            }
            (tool, disks, rows)
        }
    }
}

pub fn judge_disk(cfg: &Config, d: &DiskReport) -> Vec<Check> {
    let c = &cfg.disk_health;
    let mut rows = vec![];
    if c.enabled {
        let label = format!("{} health", d.title());
        let id = format!("disk:{}", d.key());
        let (warn, crit) = cfg.levels(&id, c.warn_percent, c.critical_percent);
        let limits = format!("alert <{}%, warn <{}%", num(crit), num(warn));
        let (status, value) = match d.health_percent {
            Some(h) => {
                let why = d.findings.iter().map(|f| f.text.as_str()).collect::<Vec<_>>().join("; ");
                (low(h, warn, crit), if why.is_empty() { format!("{}%", num(h)) } else { format!("{}% ({why})", num(h)) })
            }
            None => (Status::Unknown, d.note.clone()),
        };
        rows.push(check(id, G_DISK, label, status, value, limits));
    }
    if c.temperature_enabled {
        if let Some(t) = d.data.temperature_c {
            let id = format!("disk_temp:{}", d.key());
            let (warn, crit) = cfg.levels(&id, c.temperature_warn_c, c.temperature_critical_c);
            rows.push(check(
                id,
                G_DISK,
                format!("{} temperature", d.title()),
                high(t, warn, crit),
                format!("{}C", num(t)),
                format!("warn {}C, alert {}C", num(warn), num(crit)),
            ));
        }
    }
    rows
}

// ------------------------------------------------------------------- space

/// On volumes smaller than this only the percentage rule applies. Otherwise a
/// 12 GB recovery partition could never satisfy a 20 GB minimum.
const SMALL_VOLUME_GB: f64 = 32.0;

fn excluded(cfg: &Config, v: &Volume) -> bool {
    let clean = |s: &str| s.trim().trim_end_matches(['\\', '/']).to_ascii_lowercase();
    cfg.disk_free.exclude.iter().any(|e| clean(e) == clean(&v.name))
}

pub fn judge_space(cfg: &Config, v: &Volume) -> (Status, String) {
    let c = &cfg.disk_free;
    let id = format!("space:{}", v.name);
    let own = cfg.limit(&id);
    let (warn, crit) = cfg.levels(&id, c.warn_percent, c.critical_percent);
    let own_gb = own.map_or((None, None), |l| (l.warn_gb, l.alert_gb));
    let small = v.total_gb() < SMALL_VOLUME_GB;
    // On a small volume only gigabytes chosen for exactly this volume count.
    let gb = |own: Option<f64>, shared: f64| own.unwrap_or(if small { 0.0 } else { shared });
    let (warn_gb, crit_gb) = (gb(own_gb.0, c.warn_gb), gb(own_gb.1, c.critical_gb));
    let by_percent = low(v.free_percent(), warn, crit);
    if small && own_gb == (None, None) {
        return (by_percent, format!("alert <{}%, warn <{}% (small volume)", num(crit), num(warn)));
    }
    let limit = format!("alert <{}% or <{}GB, warn <{}% or <{}GB", num(crit), num(crit_gb), num(warn), num(warn_gb));
    let by_gb = low(v.free_gb(), warn_gb, crit_gb);
    let worst = if by_percent == Status::Critical || by_gb == Status::Critical {
        Status::Critical
    } else if by_percent == Status::Warn || by_gb == Status::Warn {
        Status::Warn
    } else {
        Status::Ok
    };
    (worst, limit)
}

pub fn space(cfg: &Config, volumes: &[Volume]) -> Vec<Check> {
    let mut rows = vec![];
    for v in volumes.iter().filter(|v| !excluded(cfg, v)) {
        if cfg.disk_free.enabled {
            let (status, limit) = judge_space(cfg, v);
            let value = format!("{}GB free of {}GB ({}%)", num(v.free_gb()), num(v.total_gb()), num(v.free_percent()));
            rows.push(check(format!("space:{}", v.name), G_SPACE, format!("Free space {}", v.name), status, value, limit));
        }
        if cfg.volume_writable.enabled {
            let (status, value) = if v.read_only { (Status::Critical, "READ-ONLY") } else { (Status::Ok, "writable") };
            rows.push(check(format!("writable:{}", v.name), G_SPACE, format!("Writable {}", v.name), status, value, "must be writable"));
        }
    }
    if volumes.is_empty() {
        rows.push(check("space", G_SPACE, "Free space", Status::Unknown, "no local volumes found", ""));
    }
    rows
}

// ------------------------------------------------------------------ system

fn system(cfg: &Config, ctx: &Context) -> Vec<Check> {
    let mut rows = vec![];
    let mut percent = |id: &str, label: &str, v: Option<f64>, note: String, warn: f64, crit: f64| {
        let limit = format!("warn {}%, alert {}%", num(warn), num(crit));
        rows.push(match v {
            Some(v) => check(id, G_SYSTEM, label, high(v, warn, crit), format!("{}%{note}", num(v)), limit),
            None => check(id, G_SYSTEM, label, Status::Unknown, "not available", limit),
        });
    };
    if cfg.cpu.enabled {
        let note = ctx.cpu.map(|c| format!(" (over {})", duration(c.1))).unwrap_or_default();
        percent("cpu", "CPU average", ctx.cpu.map(|c| c.0), note, cfg.cpu.warn_percent, cfg.cpu.critical_percent);
    }
    if cfg.memory.enabled {
        percent("memory", "Memory", ctx.memory, String::new(), cfg.memory.warn_percent, cfg.memory.critical_percent);
    }
    if cfg.swap.enabled {
        match platform::swap_percent() {
            Some(v) if v < 0.0 => rows.push(check("swap", G_SYSTEM, "Pagefile", Status::Ok, if cfg!(target_os = "macos") { "managed by macOS" } else { "no pagefile configured" }, "")),
            v => percent("swap", "Pagefile", v, String::new(), cfg.swap.warn_percent, cfg.swap.critical_percent),
        }
    }
    if cfg.system_temperature.enabled {
        let c = &cfg.system_temperature;
        let sensors = platform::system_temperatures();
        if sensors.is_empty() {
            let limit = format!("warn {}C, alert {}C", num(c.warn_c), num(c.critical_c));
            rows.push(check("temperature", G_SYSTEM, "System temperature", Status::Unknown, "no sensor available to SBHA on this computer", limit));
        }
        for (name, t) in sensors {
            let id = format!("temperature:{name}");
            let (warn, crit) = cfg.levels(&id, c.warn_c, c.critical_c);
            rows.push(check(id, G_SYSTEM, format!("Temperature {name}"), high(t, warn, crit), format!("{}C", num(t)), format!("warn {}C, alert {}C", num(warn), num(crit))));
        }
    }
    if cfg.clock.enabled {
        rows.push(clock(cfg, ctx));
    }
    if cfg.pending_reboot.enabled {
        rows.push(judge_pending_reboot(platform::reboot_pending(), ctx.reboot_pending_since, ctx.now, cfg.pending_reboot.critical_after_days));
    }
    if cfg.ups.enabled {
        rows.push(judge_ups(cfg, platform::battery()));
    }
    if cfg.unexpected_reboot.enabled {
        rows.push(judge_reboots(&ctx.reboots, ctx.now));
    }
    rows
}

fn clock(cfg: &Config, ctx: &Context) -> Check {
    let drift = if cfg.clock.url.is_empty() {
        ctx.drift.filter(|d| (ctx.now - d.1).abs() < 3600 * 2).map(|d| d.0)
    } else {
        crate::kuma::get(&cfg.clock.url, Duration::from_secs(10)).ok().and_then(|r| r.drift)
    };
    judge_clock(drift, cfg.clock.warn_seconds, cfg.clock.critical_seconds)
}

pub fn judge_clock(drift: Option<f64>, warn: f64, crit: f64) -> Check {
    let limit = format!("warn {}s, alert {}s", num(warn), num(crit));
    match drift {
        None => check("clock", G_SYSTEM, "Clock", Status::Unknown, "not compared yet (needs a server response)", limit),
        Some(d) => {
            let word = if d.abs() < 2.0 { "correct".into() } else { format!("{} {}", duration(d.abs() as i64), if d > 0.0 { "behind" } else { "ahead" }) };
            check("clock", G_SYSTEM, "Clock", high(d.abs(), warn, crit), word, limit)
        }
    }
}

pub fn judge_pending_reboot(reasons: Option<Vec<String>>, since: Option<i64>, now: i64, crit_days: u64) -> Check {
    let limit = if crit_days > 0 { format!("warn, alert after {crit_days} days") } else { "warn".into() };
    let row = |s, v: String| check("pending_reboot", G_SYSTEM, "Pending reboot", s, v, limit.clone());
    match reasons {
        None => row(Status::Unknown, "not available".into()),
        Some(r) if r.is_empty() => row(Status::Ok, "no".into()),
        Some(r) => {
            let age = since.map(|s| now - s).unwrap_or(0);
            let late = crit_days > 0 && age >= crit_days as i64 * 86400;
            row(if late { Status::Critical } else { Status::Warn }, format!("restart needed: {} (seen for {})", r.join(", "), duration(age)))
        }
    }
}

pub struct Battery {
    pub on_battery: bool,
    pub percent: Option<f64>,
}

pub fn judge_ups(cfg: &Config, b: Option<Battery>) -> Check {
    let c = &cfg.ups;
    let limit = format!("on battery: warn <{}%, alert <{}%", num(c.warn_percent), num(c.critical_percent));
    let (status, value) = match b {
        None => (Status::Ok, "no battery or UPS connected".into()),
        Some(Battery { on_battery: false, percent }) => (Status::Ok, format!("on mains{}", percent.map(|p| format!(", battery {}%", num(p))).unwrap_or_default())),
        Some(Battery { percent: None, .. }) => (Status::Unknown, "on battery, charge unknown".into()),
        Some(Battery { percent: Some(p), .. }) => (low(p, c.warn_percent, c.critical_percent), format!("ON BATTERY, {}%", num(p))),
    };
    check("ups", G_SYSTEM, "UPS / battery", status, value, limit)
}

pub fn judge_reboots(times: &[i64], now: i64) -> Check {
    let recent = times.iter().filter(|t| now - **t < 86400).count();
    let (status, value) = match (recent, times.last()) {
        (0, None) => (Status::Ok, "none seen".to_string()),
        (0, Some(t)) => (Status::Ok, format!("none in 24h (last {})", crate::util::fmt_time(*t))),
        (n, Some(t)) if n >= 3 => (Status::Warn, format!("{n} unexpected reboots in 24h, last {}", crate::util::fmt_time(*t))),
        (n, _) => (Status::Ok, format!("{n} unexpected reboot(s) in 24h")),
    };
    check("unexpected_reboot", G_SYSTEM, "Unexpected reboots", status, value, "warn at 3 in 24h")
}

// --------------------------------------------------------------- antivirus

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Defender {
    pub realtime: Option<bool>,
    pub signature_age_days: Option<f64>,
    /// "Normal", "Passive Mode", "Not running", ... (empty on older systems)
    pub mode: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Guarding {
    On,
    Off,
    Paused,
    Expired,
}

/// An antivirus as it reports itself to the Windows Security Center.
#[derive(Debug, Clone, PartialEq)]
pub struct Product {
    pub name: String,
    pub state: Guarding,
    pub up_to_date: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Protection {
    /// None: this Windows has no Security Center (Windows Server).
    pub products: Option<Vec<Product>>,
    /// Then: antivirus drivers other than Defender's, and whether they run.
    /// None: could not be read completely.
    pub drivers: Option<Vec<(String, bool)>>,
    pub defender: Option<Defender>,
}

fn antivirus(cfg: &Config) -> Vec<Check> {
    if !cfg.antivirus.enabled || !cfg!(windows) {
        return vec![];
    }
    vec![judge_antivirus(cfg, &platform::antivirus())]
}

/// One working antivirus is enough; others are normally switched off then.
pub fn judge_antivirus(cfg: &Config, p: &Protection) -> Check {
    let c = &cfg.antivirus;
    let bad = if c.critical { Status::Critical } else { Status::Warn };
    let row = |s, v: String| check("antivirus", G_SYSTEM, "Antivirus", s, v, "one antivirus on and up to date");
    let Some(products) = &p.products else { return judge_server(cfg, p) };
    let on: Vec<&Product> = products.iter().filter(|x| x.state == Guarding::On).collect();
    let mut good = vec![];
    let mut problems = vec![];
    for x in &on {
        // Defender tells the exact age, and its limit can be chosen.
        let own = p.defender.as_ref().filter(|_| x.name.contains("Defender")).map(|d| judge_defender(cfg, Some(d))).filter(|r| r.status != Status::Unknown);
        match own {
            Some(r) if r.status == Status::Ok => good.push(r.value),
            Some(r) => problems.push(r.value),
            None if x.up_to_date => good.push(format!("{}: on, up to date", x.name)),
            None => problems.push(format!("{}: on, but its virus definitions are out of date", x.name)),
        }
    }
    if !good.is_empty() {
        return row(Status::Ok, good.join("; "));
    }
    if !problems.is_empty() {
        return row(bad, problems.join("; "));
    }
    let others: Vec<String> = products
        .iter()
        .map(|x| {
            let word = match x.state {
                Guarding::Paused => "paused",
                Guarding::Expired => "expired",
                _ => "off",
            };
            format!("{} is {word}", x.name)
        })
        .collect();
    row(bad, if others.is_empty() { "NO antivirus is installed".into() } else { format!("NO antivirus is on ({})", others.join(", ")) })
}

/// Windows Server keeps no list of antivirus products. But each one must load a
/// file-scanning driver from a range that Microsoft reserves for antivirus.
fn judge_server(cfg: &Config, p: &Protection) -> Check {
    let bad = if cfg.antivirus.critical { Status::Critical } else { Status::Warn };
    let row = |s, v: String| check("antivirus", G_SYSTEM, "Antivirus", s, v, "one antivirus running");
    let defender = judge_defender(cfg, p.defender.as_ref());
    let running: Vec<&str> = p.drivers.iter().flatten().filter(|d| d.1).map(|d| d.0.as_str()).collect();
    if defender.status == Status::Ok {
        return defender;
    }
    if !running.is_empty() {
        return row(Status::Ok, format!("{}: running (Windows Server does not tell how current it is)", running.join(", ")));
    }
    // Defender is there and has a problem of its own.
    if defender.status != Status::Unknown {
        return defender;
    }
    let Some(drivers) = &p.drivers else { return row(Status::Unknown, "Windows did not say which antivirus is installed".into()) };
    match drivers.first() {
        Some(d) => row(bad, format!("{} is installed but NOT running", d.0)),
        None => row(bad, "NO active antivirus found".into()),
    }
}

fn judge_defender(cfg: &Config, d: Option<&Defender>) -> Check {
    let c = &cfg.antivirus;
    let bad = if c.critical { Status::Critical } else { Status::Warn };
    let limit = format!("protection on, definitions under {} days old", num(c.max_signature_age_days));
    let row = |s, v: String| check("antivirus", G_SYSTEM, "Antivirus", s, format!("Windows Defender: {v}"), limit.clone());
    let Some(d) = d else { return check("antivirus", G_SYSTEM, "Antivirus", Status::Unknown, "Windows does not say which antivirus is active", limit) };
    if !(d.mode.is_empty() || d.mode.eq_ignore_ascii_case("normal")) {
        return row(Status::Unknown, format!("not the active antivirus ({}), and Windows does not name another", d.mode));
    }
    match (d.realtime, d.signature_age_days) {
        (Some(false), _) => row(bad, "real-time protection is OFF".into()),
        (Some(true), Some(a)) if a > c.max_signature_age_days => row(bad, format!("definitions are {} days old", num(a))),
        (Some(true), Some(a)) => row(Status::Ok, format!("on, definitions {} days old", num(a))),
        (Some(true), None) => row(Status::Ok, "on".into()),
        (None, _) => row(Status::Unknown, "state not reported".into()),
    }
}

// ----------------------------------------------------- services and backup

/// "3306" or "192.168.1.5:80"
pub fn port_target(t: &str) -> Option<String> {
    let t = t.trim();
    if t.parse::<u16>().is_ok_and(|p| p > 0) {
        return Some(format!("127.0.0.1:{t}"));
    }
    let (h, p) = t.rsplit_once(':')?;
    (!h.is_empty() && p.parse::<u16>().is_ok_and(|p| p > 0)).then(|| t.to_string())
}

/// Name lookups have no timeout of their own, so they run on a side thread.
fn resolve(target: String, timeout: Duration) -> Result<Vec<std::net::SocketAddr>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(target.to_socket_addrs().map(|a| a.collect::<Vec<_>>()).map_err(|e| e.to_string()));
    });
    match rx.recv_timeout(timeout) {
        Ok(Ok(v)) if !v.is_empty() => Ok(v),
        Ok(Err(e)) => Err(e),
        _ => Err("name lookup failed".into()),
    }
}

fn connect(target: &str, timeout: Duration) -> Result<(), String> {
    let mut last = String::from("no address");
    for a in resolve(target.to_string(), timeout)?.iter().take(3) {
        match TcpStream::connect_timeout(a, timeout) {
            Ok(_) => return Ok(()),
            Err(e) => last = e.kind().to_string(),
        }
    }
    Err(last)
}

fn services(cfg: &Config) -> Vec<Check> {
    let mut rows = vec![];
    let good = |ok: bool| if ok { Status::Ok } else { Status::Critical };
    if cfg.processes.enabled && !cfg.processes.names.is_empty() {
        let running = platform::processes();
        for name in &cfg.processes.names {
            let (s, v) = match &running {
                None => (Status::Unknown, "program list not available"),
                Some(r) if process_running(name, r) => (Status::Ok, "running"),
                Some(_) => (Status::Critical, "NOT RUNNING"),
            };
            rows.push(check(format!("process:{name}"), G_SERVICES, format!("Program {name}"), s, v, "must be running"));
        }
    }
    if cfg.services.enabled {
        for name in &cfg.services.names {
            let (s, v) = match platform::service_running(name) {
                Ok(true) => (Status::Ok, "running".to_string()),
                Ok(false) => (Status::Critical, "NOT RUNNING".into()),
                Err(e) => (Status::Unknown, e),
            };
            rows.push(check(format!("service:{name}"), G_SERVICES, format!("Service {name}"), s, v, "must be running"));
        }
    }
    if cfg.ports.enabled {
        for p in &cfg.ports.names {
            let r = connect(&port_target(p).unwrap_or_default(), Duration::from_secs(4));
            let v = r.as_ref().map(|_| "open".to_string()).unwrap_or_else(|e| format!("CLOSED ({e})"));
            rows.push(check(format!("port:{p}"), G_SERVICES, format!("Port {p}"), good(r.is_ok()), v, "must accept connections"));
        }
    }
    if cfg.http.enabled {
        for u in &cfg.http.names {
            let (ok, v) = match crate::kuma::get(u, Duration::from_secs(10)) {
                Ok(r) => ((200..400).contains(&r.status), format!("HTTP {}", r.status)),
                Err(e) => (false, format!("no answer ({})", crate::util::cut(&e, 90))),
            };
            rows.push(check(format!("http:{u}"), G_SERVICES, format!("Web {u}"), good(ok), v, "must answer HTTP 2xx/3xx"));
        }
    }
    if cfg.backup.enabled {
        for p in cfg.backup.paths() {
            rows.push(judge_backup(cfg, p, newest_file(Path::new(p)), SystemTime::now()));
        }
    }
    rows
}

pub fn process_running(name: &str, running: &[String]) -> bool {
    let strip = |s: &str| {
        let s = s.trim().to_ascii_lowercase();
        s.strip_suffix(".exe").map(str::to_string).unwrap_or(s)
    };
    let want = strip(name);
    running.iter().any(|r| strip(r) == want)
}

/// Err: the path does not exist. Ok(None): the folder has no files.
pub fn newest_file(path: &Path) -> Result<Option<SystemTime>, String> {
    let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "backup path not found".to_string(),
        k => format!("backup path not readable: {k}"),
    })?;
    if meta.is_file() {
        return Ok(meta.modified().ok());
    }
    fn walk(dir: &Path, depth: u32, best: &mut Option<SystemTime>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() && depth > 0 {
                walk(&e.path(), depth - 1, best);
            } else if m.is_file() {
                *best = (*best).max(m.modified().ok());
            }
        }
    }
    let mut best = None;
    walk(path, 4, &mut best);
    Ok(best)
}

pub fn judge_backup(cfg: &Config, path: &str, newest: Result<Option<SystemTime>, String>, now: SystemTime) -> Check {
    let id = format!("backup:{path}");
    let (warn, crit) = cfg.levels(&id, cfg.backup.warn_hours, cfg.backup.critical_hours);
    let (status, value) = match newest {
        Err(e) => (Status::Critical, e),
        Ok(None) => (Status::Critical, "no backup file found".into()),
        Ok(Some(t)) => {
            let hours = now.duration_since(t).map(|d| d.as_secs_f64() / 3600.0).unwrap_or(0.0);
            (high(hours, warn, crit), format!("newest backup is {} old", duration((hours * 3600.0) as i64)))
        }
    };
    check(id, G_SERVICES, format!("Backup {path}"), status, value, format!("warn {}h, alert {}h", num(warn), num(crit)))
}

// ----------------------------------------------------------------- network

fn network(cfg: &Config, ctx: &Context) -> Vec<Check> {
    let mut rows = vec![];
    if cfg.lan.enabled {
        let bad = if cfg.lan.critical { Status::Critical } else { Status::Warn };
        let (s, v) = match platform::gateway() {
            None => (bad, "no gateway configured or found".to_string()),
            Some((ip, true)) => (Status::Ok, format!("{ip} answers")),
            Some((ip, false)) => (bad, format!("{ip} does not answer")),
        };
        rows.push(check("gateway", G_NETWORK, "Local gateway", s, v, "must answer"));
        let host = if cfg.lan.dns_host.is_empty() { crate::kuma::host(&ctx.kuma_url) } else { Some(cfg.lan.dns_host.clone()) }.unwrap_or_else(|| "one.one.one.one".into());
        let r = resolve(format!("{host}:443"), Duration::from_secs(6));
        let (s, v) = if r.is_ok() { (Status::Ok, format!("{host} found")) } else { (bad, format!("{host} cannot be looked up")) };
        rows.push(check("dns", G_NETWORK, "DNS", s, v, "must resolve"));
    }
    if cfg.internet.enabled {
        let ok = cfg.internet.targets.iter().any(|t| connect(t, Duration::from_secs(4)).is_ok());
        let (s, v) = if ok { (Status::Ok, "connected") } else { (Status::Warn, "no internet connection") };
        rows.push(check("internet", G_NETWORK, "Internet", s, v, "information only"));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vol(total: f64, free: f64) -> Volume {
        Volume { name: "C:".into(), total: total * 1e9, free: free * 1e9, read_only: false }
    }

    #[test]
    fn disk_space_fails_on_percent_or_gigabytes() {
        let mut c = Config::default();
        let s = |c: &Config, t, f| judge_space(c, &vol(t, f)).0;
        assert_eq!(s(&c, 1000.0, 500.0), Status::Ok);
        assert_eq!(s(&c, 1000.0, 90.0), Status::Critical); // 9 %, but 90 GB
        assert_eq!(s(&c, 100.0, 18.0), Status::Critical); // 18 %, but 18 GB
        assert_eq!(s(&c, 1000.0, 120.0), Status::Warn); // 12 %
        assert_eq!(s(&c, 200.0, 45.0), Status::Warn); // 22 %, 45 GB
        c.disk_free.critical_gb = 100.0;
        assert_eq!(s(&c, 500.0, 99.0), Status::Critical);
        assert_eq!(s(&c, 12.0, 6.0), Status::Ok); // small recovery partition
        assert_eq!(s(&c, 12.0, 1.0), Status::Critical);
    }

    #[test]
    fn read_only_volume_is_critical_and_exclusion_works() {
        let mut c = Config::default();
        let v = Volume { read_only: true, ..vol(1000.0, 500.0) };
        assert!(space(&c, &[v.clone()]).iter().any(|r| r.status == Status::Critical));
        c.disk_free.exclude = vec!["c:\\".into()];
        assert!(space(&c, &[v]).is_empty());
    }

    #[test]
    fn backup_age() {
        let c = Config::default();
        let now = SystemTime::now();
        let at = |h: u64| judge_backup(&c, "D:", Ok(Some(now - Duration::from_secs(h * 3600))), now).status;
        assert_eq!((at(5), at(21), at(27)), (Status::Ok, Status::Warn, Status::Critical));
        assert_eq!(judge_backup(&c, "D:", Ok(None), now).status, Status::Critical);
        assert_eq!(judge_backup(&c, "D:", newest_file(Path::new("/no/such/path")), now).status, Status::Critical);
    }

    #[test]
    fn newest_file_looks_into_subfolders() {
        let dir = std::env::temp_dir().join(format!("sbha-bak-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        assert_eq!(newest_file(&dir).unwrap(), None);
        std::fs::write(dir.join("a/b/x.bak"), "x").unwrap();
        assert!(newest_file(&dir).unwrap().is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clock_drift() {
        let s = |d| judge_clock(d, 60.0, 300.0).status;
        assert_eq!(s(None), Status::Unknown);
        assert_eq!((s(Some(1.0)), s(Some(-61.0)), s(Some(301.0))), (Status::Ok, Status::Warn, Status::Critical));
    }

    #[test]
    fn ups_judgement() {
        let c = Config::default();
        let s = |on_battery, percent| judge_ups(&c, Some(Battery { on_battery, percent })).status;
        assert_eq!(judge_ups(&c, None).status, Status::Ok);
        assert_eq!(s(false, Some(10.0)), Status::Ok);
        assert_eq!((s(true, Some(80.0)), s(true, Some(49.0)), s(true, Some(29.0))), (Status::Ok, Status::Warn, Status::Critical));
        assert_eq!(s(true, None), Status::Unknown);
    }

    #[test]
    fn each_component_uses_its_own_limits() {
        let mut c = Config::default();
        let set = |c: &mut Config, i: &str, k: &str, v: &str| c.set_limit(i, k, v, "").unwrap();
        set(&mut c, "space:D:", "alert", "2");
        set(&mut c, "space:D:", "warn", "4");
        set(&mut c, "space:D:", "alert_gb", "0");
        set(&mut c, "space:D:", "warn_gb", "0");
        let at = |c: &Config, name: &str, free| judge_space(c, &Volume { name: name.into(), ..vol(1000.0, free) }).0;
        assert_eq!((at(&c, "C:", 50.0), at(&c, "D:", 50.0), at(&c, "D:", 30.0), at(&c, "D:", 10.0)), (Status::Critical, Status::Ok, Status::Warn, Status::Critical));
        // Gigabytes chosen for a small volume count, shared ones do not.
        let small = |c: &Config| judge_space(c, &vol(16.0, 8.0)).0;
        assert_eq!(small(&c), Status::Ok);
        set(&mut c, "space:C:", "alert_gb", "9");
        assert_eq!(small(&c), Status::Critical);

        let disk = |serial: &str| {
            let j = serde_json::json!({"serial_number": serial, "temperature": {"current": 65}});
            DiskReport { health_percent: Some(40.0), ..smart::report(0, "/dev/sda", &j, &c.disk_health) }
        };
        let mut own = c.clone();
        set(&mut own, "disk:NVME1", "warn", "30");
        set(&mut own, "disk_temp:NVME1", "alert", "82");
        set(&mut own, "disk_temp:NVME1", "warn", "72");
        own.validate().unwrap();
        let s = |x: &str| judge_disk(&own, &disk(x)).iter().map(|r| r.status).collect::<Vec<_>>();
        assert_eq!((s("NVME1"), s("HDD2")), (vec![Status::Ok, Status::Ok], vec![Status::Warn, Status::Critical]));

        set(&mut c, "backup:E:\\Weekly", "alert", "200");
        set(&mut c, "backup:E:\\Weekly", "warn", "180");
        c.backup.path = "D:\\Daily; E:\\Weekly;".into();
        assert_eq!(c.backup.paths(), ["D:\\Daily", "E:\\Weekly"]);
        let now = SystemTime::now();
        let old = |p| judge_backup(&c, p, Ok(Some(now - Duration::from_secs(100 * 3600))), now).status;
        assert_eq!((old("D:\\Daily"), old("E:\\Weekly")), (Status::Critical, Status::Ok));
    }

    #[test]
    fn any_antivirus_counts() {
        use Guarding::*;
        let mut c = Config::default();
        let d = |rt, age, mode: &str| Some(Defender { realtime: rt, signature_age_days: age, mode: mode.into() });
        let p = |list: &[(&str, Guarding, bool)], defender| Protection { drivers: None, products: Some(list.iter().map(|x| Product { name: x.0.into(), state: x.1, up_to_date: x.2 }).collect()), defender };
        let passive = || d(Some(false), None, "Not running");
        let r = judge_antivirus(&c, &p(&[("Any Security", On, true), ("Windows Defender", Off, true)], passive()));
        assert_eq!((r.status, r.value.as_str()), (Status::Ok, "Any Security: on, up to date"));
        let s = |c: &Config, x: Protection| judge_antivirus(c, &x).status;
        assert_eq!(s(&c, p(&[("Any Security", On, false)], passive())), Status::Warn);
        assert_eq!(s(&c, p(&[("Any Security", Expired, true), ("Windows Defender", Off, true)], passive())), Status::Warn);
        assert_eq!(s(&c, p(&[], None)), Status::Warn);
        // Defender itself: its own age limit counts.
        assert_eq!(s(&c, p(&[("Windows Defender", On, true)], d(Some(true), Some(1.0), "Normal"))), Status::Ok);
        assert_eq!(s(&c, p(&[("Windows Defender", On, true)], d(Some(true), Some(9.0), "Normal"))), Status::Warn);
        assert_eq!(s(&c, p(&[("Windows Defender", On, true)], None)), Status::Ok);
        // Windows Server: only Defender can be asked.
        let server = |defender| Protection { products: None, drivers: Some(vec![]), defender };
        let with = |defender, running| Protection { products: None, drivers: Some(vec![("Any Company".into(), running)]), defender };
        let r = judge_antivirus(&c, &with(passive(), true));
        assert!(r.status == Status::Ok && r.value.starts_with("Any Company: running"));
        assert_eq!(s(&c, Protection::default()), Status::Unknown);
        assert_eq!((s(&c, with(None, true)), s(&c, with(None, false))), (Status::Ok, Status::Warn));
        assert_eq!(s(&c, with(d(Some(false), None, "Normal"), true)), Status::Ok);
        assert_eq!(s(&c, server(d(Some(false), None, "Normal"))), Status::Warn);
        assert_eq!(s(&c, server(d(Some(true), Some(1.0), ""))), Status::Ok);
        assert_eq!((s(&c, server(passive())), s(&c, server(None))), (Status::Warn, Status::Warn));
        c.antivirus.critical = true;
        assert_eq!(s(&c, server(d(Some(false), Some(0.0), "Normal"))), Status::Critical);
        assert_eq!(s(&c, p(&[("Any Security", Off, true)], None)), Status::Critical);
    }

    #[test]
    fn pending_reboot_and_reboot_counts() {
        let day = 86400;
        let p = |since, days| judge_pending_reboot(Some(vec!["Windows Update".into()]), Some(since), 10 * day, days).status;
        assert_eq!((p(0, 0), p(5 * day, 7), p(0, 7)), (Status::Warn, Status::Warn, Status::Critical));
        assert_eq!(judge_reboots(&[1, 2, 3], 100).status, Status::Warn);
        assert_eq!(judge_reboots(&[1, 2, 3], 3 * day).status, Status::Ok);
    }

    #[test]
    fn names_and_ports() {
        assert!(process_running("Tally", &["TALLY.EXE".into()]) && !process_running("sql", &["mysqld.exe".into()]));
        assert_eq!(port_target("3306").as_deref(), Some("127.0.0.1:3306"));
        assert_eq!(port_target("db:80").as_deref(), Some("db:80"));
        assert!(port_target("99999").is_none() && port_target(":80").is_none() && port_target("x").is_none());
    }
}
