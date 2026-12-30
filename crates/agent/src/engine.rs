//! The monitoring loop: run checks, decide what is confirmed, tell Kuma.

use crate::checks::{self, Check, Context, Results, Status};
use crate::config::Config;
use crate::platform::{self, CpuTimes};
use crate::util::{self, cut, duration, fmt_time, log, now, num};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub static STOP: AtomicBool = AtomicBool::new(false);

/// Latest results, shared with the web UI.
pub static LATEST: Mutex<Option<Snapshot>> = Mutex::new(None);

// ---------------------------------------------------------------- debounce

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tracker {
    pub fails: u32,
    pub passes: u32,
    pub down: bool,
    pub since: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Debouncer(pub BTreeMap<String, Tracker>);

impl Debouncer {
    /// `keep_missing` decides about a confirmed failure whose check no longer
    /// appears, for example a dying disk that has dropped off the bus.
    pub fn update(&mut self, results: &[Check], fail_cycles: u32, pass_cycles: u32, now: i64, keep_missing: impl Fn(&str) -> bool) {
        self.0.retain(|id, t| results.iter().any(|c| &c.id == id) || (t.down && keep_missing(id)));
        for c in results {
            let t = self.0.entry(c.id.clone()).or_default();
            match c.status {
                Status::Critical => {
                    t.fails = t.fails.saturating_add(1);
                    t.passes = 0;
                    if t.fails == 1 && !t.down {
                        t.since = now;
                    }
                    t.down |= t.fails >= fail_cycles;
                }
                // Not knowing is neither a failure nor a pass.
                Status::Unknown => {}
                Status::Ok | Status::Warn => {
                    t.fails = 0;
                    t.passes = t.passes.saturating_add(1);
                    if t.down && t.passes >= pass_cycles {
                        t.down = false;
                    }
                }
            }
        }
    }

    pub fn is_down(&self, id: &str) -> bool {
        self.0.get(id).is_some_and(|t| t.down)
    }
}

// ------------------------------------------------------------------- state

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiskCounters {
    pub first_seen: i64,
    pub reallocated: u64,
    pub pending: u64,
    pub offline_uncorrectable: u64,
    pub media_errors: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Push {
    pub at: i64,
    pub ok: bool,
    pub up: bool,
    pub message: String,
    pub error: String,
}

/// Survives restarts, so an outage or a confirmed failure is not forgotten.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub debounce: Debouncer,
    pub last_labels: BTreeMap<String, String>,
    pub disks: BTreeMap<String, DiskCounters>,
    pub outage_since: Option<i64>,
    pub outage_failures: Vec<String>,
    pub drift: Option<(f64, i64)>,
    pub last_push: Option<Push>,
    pub last_push_ok: Option<i64>,
    pub server_seq: i64,
    pub server_queued: usize,
    pub server_last: Option<Push>,
    pub reboot_pending_since: Option<i64>,
    pub reboots: Vec<i64>,
    pub last_seen: i64,
    pub last_uptime: i64,
    pub clean_stop: bool,
}

impl State {
    pub fn load(path: &Path) -> State {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn save(&self, path: &Path) {
        let text = serde_json::to_vec_pretty(self).expect("state serialises");
        if let Err(e) = util::write_atomic(path, &text, false) {
            log(&format!("state not saved: {e}"));
        }
    }

    /// Called once when the agent starts. Returns true for an unexpected reboot:
    /// the computer restarted although SBHA was never told to stop.
    pub fn note_start(&mut self, now: i64, uptime: i64) -> bool {
        let rebooted = self.last_seen > 0 && (uptime < self.last_uptime || (now - uptime) - (self.last_seen - self.last_uptime) > 120);
        let unexpected = rebooted && !self.clean_stop;
        if unexpected {
            self.reboots.push(now - uptime);
        }
        if rebooted {
            // A swapped disk needs a restart, so forget failures of absent disks.
            self.last_uptime = 0;
        }
        self.reboots.retain(|t| now - t < 30 * 86400);
        self.clean_stop = false;
        unexpected
    }

    /// Add "since first seen" growth to each disk, and remember new disks.
    fn note_disks(&mut self, r: &mut Results, now: i64) {
        for d in &mut r.disks {
            if d.data.serial.is_empty() || d.health_percent.is_none() {
                continue;
            }
            let get = |v: Option<u64>| v.unwrap_or(0);
            let cur = [get(d.data.reallocated), get(d.data.pending), get(d.data.offline_uncorrectable), get(d.data.media_errors)];
            let base = self.disks.entry(d.key().to_string()).or_insert(DiskCounters {
                first_seen: now,
                reallocated: cur[0],
                pending: cur[1],
                offline_uncorrectable: cur[2],
                media_errors: cur[3],
            });
            let old = [base.reallocated, base.pending, base.offline_uncorrectable, base.media_errors];
            for ((name, was), is) in ["reallocated sectors", "pending sectors", "offline-uncorrectable sectors", "media errors"].iter().zip(old).zip(cur) {
                if is > was {
                    d.growth.push(format!("{name} grew by {} since {}", is - was, &fmt_time(base.first_seen)[..10]));
                }
            }
        }
    }
}

/// Windows gives a service only seconds at shutdown, possibly in the middle of a
/// slow check, so the "normal shutdown" mark is written straight away.
pub fn mark_clean_stop(paths: &Paths) {
    let mut s = State::load(&paths.state());
    if s.last_seen > 0 {
        s.clean_stop = true;
        s.save(&paths.state());
    }
}

// ---------------------------------------------------------------- snapshot

/// What `sbha status` and the web UI show. Never contains secrets.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub version: String,
    /// Address of the web page, for users who may not read the configuration.
    #[serde(default)]
    pub web: String,
    pub name: String,
    pub at: i64,
    pub time: String,
    pub verdict: String,
    #[serde(flatten)]
    pub results: Results,
    pub confirmed_failures: Vec<String>,
    pub kuma: KumaInfo,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub server: crate::central::Info,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KumaInfo {
    pub configured: bool,
    pub url: String,
    pub ping_interval_seconds: u64,
    pub silence_grace_hours: u64,
    pub heartbeat_interval_setting: u64,
    pub last_push: Option<Push>,
    pub last_success: Option<String>,
}

pub fn snapshot(cfg: &Config, state: &State, results: Results, at: i64) -> Snapshot {
    let worst = results.checks.iter().map(|c| c.status).filter(|s| *s != Status::Unknown).max().unwrap_or(Status::Unknown);
    Snapshot {
        version: env!("CARGO_PKG_VERSION").into(),
        web: cfg.ui.bind.clone(),
        name: crate::central::name_of(cfg),
        at,
        time: fmt_time(at),
        os: crate::platform::os_name(),
        server: Default::default(),
        verdict: match worst {
            Status::Critical => "CRITICAL",
            Status::Warn => "WARNING",
            Status::Ok => "HEALTHY",
            Status::Unknown => "UNKNOWN",
        }
        .into(),
        confirmed_failures: state.debounce.0.iter().filter(|(_, t)| t.down).map(|(id, _)| state.last_labels.get(id).cloned().unwrap_or(id.clone())).collect(),
        results,
        kuma: KumaInfo {
            configured: !cfg.kuma.url.is_empty(),
            url: crate::kuma::mask(&cfg.kuma.url),
            ping_interval_seconds: cfg.agent.interval_seconds,
            silence_grace_hours: cfg.kuma.silence_grace_hours,
            heartbeat_interval_setting: cfg.kuma_heartbeat_interval(),
            last_push: state.last_push.clone(),
            last_success: state.last_push_ok.map(fmt_time),
        },
    }
}

/// e.g. "OK | Disk0 96% 41C | free 132GB | CPU 23% RAM 61%"
pub fn summary(r: &Results, down: &[String], watch: &[String], outage: Option<&str>) -> String {
    let mut parts = vec![if down.is_empty() { "OK".to_string() } else { format!("DOWN: {}", cut(&down.join("; "), 300)) }];
    for d in &r.disks {
        let mut s = format!("Disk{}", d.index);
        s += &d.health_percent.map(|h| format!(" {}%", num(h))).unwrap_or_else(|| " health unknown".into());
        s += &d.data.temperature_c.map(|t| format!(" {}C", num(t))).unwrap_or_default();
        parts.push(s);
    }
    if r.disks.is_empty() && r.checks.iter().any(|c| c.id == "disk_health") {
        parts.push("disk health unknown".into());
    }
    parts.extend(r.free_gb.map(|g| format!("free {g:.0}GB")));
    let usage: Vec<String> = [("CPU", r.cpu), ("RAM", r.memory)].iter().filter_map(|(n, v)| v.map(|v| format!("{n} {v:.0}%"))).collect();
    if !usage.is_empty() {
        parts.push(usage.join(" "));
    }
    if !watch.is_empty() {
        parts.push(format!("WARN: {}", cut(&watch.join("; "), 220)));
    }
    parts.extend(outage.map(|o| cut(o, 250)));
    parts.join(" | ")
}

fn describe(c: &Check) -> String {
    let group = if c.id.starts_with("disk:") { "Hard disk health: " } else { "" };
    format!("{group}{} {}", c.label, c.value)
}

// ------------------------------------------------------------------ engine

#[derive(Clone)]
pub struct Paths {
    pub config: PathBuf,
}

impl Paths {
    fn beside(&self, name: &str) -> PathBuf {
        self.config.parent().unwrap_or(Path::new(".")).join(name)
    }
    pub fn state(&self) -> PathBuf {
        self.beside("state.json")
    }
    pub fn snapshot(&self) -> PathBuf {
        self.beside("status.json")
    }
    pub fn identity(&self) -> PathBuf {
        self.beside("server.json")
    }
    pub fn queue(&self) -> PathBuf {
        self.beside("server-queue.jsonl")
    }
    pub fn log(&self) -> PathBuf {
        self.beside("sbha.log")
    }
}

pub struct Engine {
    paths: Paths,
    cfg: Config,
    cfg_error: String,
    pub state: State,
    last_cpu: Option<(CpuTimes, Instant)>,
    memory: Vec<f64>,
    push_enabled: bool,
    central: crate::central::Central,
}

fn active_now(cfg: &Config) -> bool {
    let t = platform::local_time(now());
    let minute = t[3] as u32 * 60 + t[4] as u32;
    match (util::parse_hhmm(&cfg.agent.active_start), util::parse_hhmm(&cfg.agent.active_end)) {
        (Some(a), Some(b)) if cfg.agent.active_hours_enabled => util::in_window(minute, a, b),
        _ => true,
    }
}

/// Wait, but return early when asked to stop. False means stop.
fn pause(d: Duration) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if STOP.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200).min(end.saturating_duration_since(Instant::now())));
    }
    !STOP.load(Ordering::Relaxed)
}

impl Engine {
    pub fn new(paths: Paths, push_enabled: bool) -> Engine {
        let state = State::load(&paths.state());
        Engine { paths, cfg: Config::default(), cfg_error: String::new(), state, last_cpu: None, memory: vec![], push_enabled, central: Default::default() }
    }

    /// A broken edit must not stop monitoring: keep the last good settings.
    pub fn reload(&mut self) {
        match Config::load(&self.paths.config) {
            Ok(c) => {
                if !self.cfg_error.is_empty() {
                    log("configuration is valid again");
                }
                self.cfg_error.clear();
                if c != self.cfg {
                    log("configuration loaded");
                    if let Ok(t) = std::fs::read_to_string(&self.paths.config) {
                        for k in crate::config::unknown_keys(&t) {
                            log(&format!("configuration: unknown setting {k} ignored (typing mistake?)"));
                        }
                    }
                }
                self.cfg = c;
            }
            Err(e) if e != self.cfg_error => {
                log(&format!("configuration problem, keeping the previous settings: {e}"));
                self.cfg_error = e;
            }
            Err(_) => {}
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    fn sample(&mut self) {
        self.memory.extend(platform::memory_percent());
    }

    fn context(&mut self) -> Context {
        let cur = platform::cpu_times().map(|t| (t, Instant::now()));
        let cpu = match (self.last_cpu, cur) {
            (Some((a, at)), Some((b, bt))) => platform::cpu_between(a, b).map(|p| (p, bt.duration_since(at).as_secs().max(1) as i64)),
            _ => None,
        };
        self.last_cpu = cur;
        self.sample();
        let memory = (!self.memory.is_empty()).then(|| self.memory.iter().sum::<f64>() / self.memory.len() as f64);
        self.memory.clear();
        let t = now();
        let pending = platform::reboot_pending().is_some_and(|r| !r.is_empty());
        self.state.reboot_pending_since = pending.then(|| self.state.reboot_pending_since.unwrap_or(t));
        Context {
            now: t,
            cpu,
            memory,
            drift: self.state.drift,
            reboot_pending_since: self.state.reboot_pending_since,
            reboots: self.state.reboots.clone(),
            kuma_url: self.cfg.kuma.url.clone(),
        }
    }

    /// One look at everything, without touching alert state. Used by `status`.
    pub fn look(&mut self) -> Snapshot {
        self.last_cpu = platform::cpu_times().map(|t| (t, Instant::now()));
        std::thread::sleep(Duration::from_secs(2));
        let ctx = self.context();
        let mut r = checks::run_all(&self.cfg, &ctx);
        self.state.note_disks(&mut r, ctx.now);
        let mut s = snapshot(&self.cfg, &self.state, r, ctx.now);
        s.server = crate::central::info(&self.cfg, &self.paths, &self.state);
        s
    }

    pub fn cycle(&mut self) {
        self.reload();
        let ctx = self.context();
        let mut r = checks::run_all(&self.cfg, &ctx);
        self.state.note_disks(&mut r, ctx.now);
        self.judge(&r, ctx.now);
        if self.push_enabled {
            self.report(&r);
        }
        self.state.last_seen = now();
        self.state.last_uptime = platform::uptime_seconds();
        let mut snap = snapshot(&self.cfg, &self.state, r, ctx.now);
        if self.push_enabled {
            let label = |id: &String| cut(self.state.last_labels.get(id).unwrap_or(id), 280);
            let down = self.state.debounce.0.iter().filter(|(_, t)| t.down).map(|(id, _)| (id.clone(), label(id))).collect();
            self.central.report(&self.cfg, &self.paths, &mut self.state, &snap, &down, !active_now(&self.cfg));
        }
        snap.server = crate::central::info(&self.cfg, &self.paths, &self.state);
        if self.push_enabled {
            self.state.clean_stop = STOP.load(Ordering::Relaxed);
            self.state.save(&self.paths.state());
            if let Ok(t) = serde_json::to_vec_pretty(&snap) {
                if let Err(e) = util::write_atomic(&self.paths.snapshot(), &t, false) {
                    log(&format!("status file not saved: {e}"));
                }
            }
        }
        *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(snap);
    }

    fn judge(&mut self, r: &Results, t: i64) {
        let before = self.state.debounce.clone();
        let same_boot = self.state.last_uptime > 0;
        let watch_disks = self.cfg.disk_health.enabled;
        let a = &self.cfg.agent;
        let off = |id: &str| self.cfg.limit(id).is_some_and(|l| l.ignore);
        self.state.debounce.update(&r.checks, a.fail_cycles, a.pass_cycles, t, |id| id.starts_with("disk:") && same_boot && watch_disks && !off(id));
        for c in &r.checks {
            let (was, is) = (before.is_down(&c.id), self.state.debounce.is_down(&c.id));
            if is || c.status == Status::Critical {
                self.state.last_labels.insert(c.id.clone(), cut(&describe(c), 200));
            }
            if is && !was {
                log(&format!("CONFIRMED FAILURE: {}", describe(c)));
            } else if was && !is {
                log(&format!("recovered: {}", describe(c)));
            } else if c.status == Status::Critical && !is && before.0.get(&c.id).map_or(true, |t| t.fails == 0) {
                log(&format!("possible failure, watching: {}", describe(c)));
            }
        }
        let d = &self.state.debounce;
        self.state.last_labels.retain(|id, _| d.0.contains_key(id));
    }

    fn report(&mut self, r: &Results) {
        let down: Vec<String> = self.state.debounce.0.iter().filter(|(_, t)| t.down).map(|(id, _)| self.state.last_labels.get(id).cloned().unwrap_or(id.clone())).collect();
        let watch: Vec<String> = r
            .checks
            .iter()
            .filter(|c| matches!(c.status, Status::Warn | Status::Critical) && !self.state.debounce.is_down(&c.id))
            .map(|c| format!("{}{} {}", if c.status == Status::Critical { "(checking) " } else { "" }, c.label, cut(&c.value, 90)))
            .collect();
        if self.cfg.kuma.url.is_empty() {
            return;
        }
        if !down.is_empty() && !active_now(&self.cfg) {
            // Sending "up" instead would be untrue; silence is covered by the grace period.
            log("failure confirmed outside active hours, alert held back");
            return;
        }
        let outage = self.state.outage_since.map(|s| {
            let what = if self.state.outage_failures.is_empty() { "nothing failed meanwhile".into() } else { format!("meanwhile: {}", self.state.outage_failures.join("; ")) };
            format!("Back after {} without contact, {what}", duration(now() - s))
        });
        let msg = summary(r, &down, &watch, outage.as_deref());
        let began = now();
        let up = down.is_empty();
        let mut result = crate::kuma::push(&self.cfg.kuma.url, up, &msg);
        for _ in 0..2 {
            if result.is_ok() || !pause(Duration::from_secs(5)) {
                break;
            }
            result = crate::kuma::push(&self.cfg.kuma.url, up, &msg);
        }
        let t = now();
        match &result {
            Ok(drift) => {
                if let Some(d) = drift {
                    self.state.drift = Some((*d, t));
                }
                if let Some(o) = &outage {
                    log(o);
                }
                self.state.outage_since = None;
                self.state.outage_failures.clear();
                self.state.last_push_ok = Some(t);
            }
            Err(e) => {
                if self.state.outage_since.is_none() {
                    log(&format!("heartbeat not delivered, checks continue: {e}"));
                    self.state.outage_since = Some(began);
                }
                for d in &down {
                    let id = d.split(" (").next().unwrap_or(d);
                    if self.state.outage_failures.len() < 20 && !self.state.outage_failures.iter().any(|f| f.starts_with(id)) {
                        self.state.outage_failures.push(cut(d, 100));
                    }
                }
            }
        }
        self.state.last_push = Some(Push { at: t, ok: result.is_ok(), up, message: msg, error: result.err().unwrap_or_default() });
    }

    pub fn run(&mut self) {
        self.reload();
        log(&format!("SkylineBiz Health Agent {} started", env!("CARGO_PKG_VERSION")));
        if self.cfg.kuma.url.is_empty() && !self.cfg.server.on() {
            log("no central server and no Uptime Kuma push URL are configured: checks run, but nobody is alerted");
        }
        if self.push_enabled && self.state.note_start(now(), platform::uptime_seconds()) {
            log("the computer restarted without a normal shutdown");
        }
        self.last_cpu = platform::cpu_times().map(|t| (t, Instant::now()));
        let mut go = pause(Duration::from_secs(3));
        while go {
            let begin = Instant::now();
            self.cycle();
            go = !STOP.load(Ordering::Relaxed);
            let interval = Duration::from_secs(self.cfg.agent.interval_seconds);
            while go && begin.elapsed() < interval {
                go = pause(Duration::from_secs(15).min(interval.saturating_sub(begin.elapsed())));
                self.sample();
            }
        }
        if self.push_enabled {
            self.state.clean_stop = true;
            self.state.save(&self.paths.state());
        }
        log("stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smart::{DiskReport, SmartData};

    fn row(id: &str, status: Status) -> Check {
        Check { id: id.into(), group: String::new(), label: id.into(), status, value: "v".into(), threshold: String::new() }
    }
    fn feed(d: &mut Debouncer, s: Status) -> bool {
        d.update(&[row("x", s)], 3, 2, 0, |_| false);
        d.is_down("x")
    }

    #[test]
    fn three_failures_down_two_passes_up() {
        use Status::*;
        let mut d = Debouncer::default();
        let got: Vec<bool> = [Critical, Critical, Ok, Critical, Critical, Critical, Ok, Critical, Ok, Warn].into_iter().map(|s| feed(&mut d, s)).collect();
        assert_eq!(got, [false, false, false, false, false, true, true, true, true, false]);
    }

    #[test]
    fn unknown_and_warnings_never_go_down() {
        let mut d = Debouncer::default();
        for _ in 0..50 {
            assert!(!feed(&mut d, Status::Unknown));
            assert!(!feed(&mut d, Status::Warn));
        }
        for _ in 0..3 {
            feed(&mut d, Status::Critical);
        }
        assert!(feed(&mut d, Status::Unknown), "unknown must not clear a confirmed failure");
    }

    #[test]
    fn vanished_disk_stays_down_but_removed_checks_do_not() {
        let mut d = Debouncer::default();
        for _ in 0..3 {
            d.update(&[row("disk:1", Status::Critical), row("cpu", Status::Critical)], 3, 2, 0, |_| false);
        }
        d.update(&[], 3, 2, 0, |id| id.starts_with("disk:"));
        assert!(d.is_down("disk:1") && !d.is_down("cpu"));
        d.update(&[], 3, 2, 0, |_| false);
        assert!(!d.is_down("disk:1"));
    }

    fn results() -> Results {
        let data = SmartData { temperature_c: Some(41.0), ..Default::default() };
        let disk = DiskReport {
            drives: vec![], own_key: String::new(), index: 0, device: "/dev/sda".into(), data, health_percent: Some(96.0), findings: vec![], notes: vec![], growth: vec![], life_estimate: None, note: String::new() };
        Results { disks: vec![disk], free_gb: Some(132.4), cpu: Some(23.2), memory: Some(61.0), ..Default::default() }
    }

    #[test]
    fn heartbeat_messages() {
        assert_eq!(summary(&results(), &[], &[], None), "OK | Disk0 96% 41C | free 132GB | CPU 23% RAM 61%");
        let blind = Results { checks: vec![row("disk_health", Status::Unknown)], ..Default::default() };
        assert_eq!(summary(&blind, &[], &[], None), "OK | disk health unknown");
        let m = summary(&results(), &["Hard disk health: Disk0 health 46%".into()], &["CPU 90%".into()], Some("Back after 3h 0m"));
        assert_eq!(m, "DOWN: Hard disk health: Disk0 health 46% | Disk0 96% 41C | free 132GB | CPU 23% RAM 61% | WARN: CPU 90% | Back after 3h 0m");
    }

    #[test]
    fn reboot_detection() {
        let mut s = State::default();
        assert!(!s.note_start(10_000, 50), "first start is not a reboot");
        (s.last_seen, s.last_uptime) = (10_000, 5_000);
        assert!(!s.clone().note_start(10_050, 5_050), "service restart only");
        assert!(s.clone().note_start(10_300, 60), "power cut");
        assert!(s.clone().note_start(90_000, 6_000), "long off, uptime already larger");
        s.clean_stop = true;
        assert!(!s.note_start(10_300, 60), "normal shutdown");
        assert!(s.reboots.is_empty());
    }

    #[test]
    fn disk_growth_is_reported_since_first_seen() {
        let (mut s, mut r) = (State::default(), results());
        r.disks[0].data.serial = "S1".into();
        r.disks[0].data.reallocated = Some(2);
        s.note_disks(&mut r, 0);
        assert!(r.disks[0].growth.is_empty());
        r.disks[0].data.reallocated = Some(5);
        s.note_disks(&mut r, 9);
        assert!(r.disks[0].growth[0].starts_with("reallocated sectors grew by 3 since "));
    }

    #[test]
    fn snapshot_never_contains_the_token() {
        let mut c = Config::default();
        c.kuma.url = "https://k/api/push/SeCrEt".into();
        let s = serde_json::to_string(&snapshot(&c, &State::default(), results(), 0)).unwrap();
        assert!(!s.contains("SeCrEt"));
        serde_json::from_str::<Snapshot>(&s).unwrap();
    }
}
