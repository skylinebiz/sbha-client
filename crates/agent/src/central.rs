//! The central server (sbha-server): joining an organization, reporting, and
//! taking over limits that were changed there.
//!
//! SBHA always starts the connection. What the server may change is decided
//! here (`allowed`), whatever the server asks for.

use crate::config::{field, from_value, set_text, show, Config, Kind, FIELDS};
use crate::engine::{Paths, Push, Snapshot, State};
use crate::util::{self, cut, log, now};
use crate::{limits, platform};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_URL: &str = "https://sbha.adrk.in";
/// Readings kept while the server cannot be reached: a month at the usual pace.
const KEEP: usize = 9000;
const BATCH: usize = 200;

/// "sbha.example.com/" -> "https://sbha.example.com". Without encryption only
/// inside the own network, because the reports show what a computer lacks.
pub fn normalise_url(text: &str) -> Result<String, String> {
    let t = text.trim().trim_end_matches('/');
    let url = if t.contains("://") { t.to_string() } else { format!("https://{t}") };
    let (scheme, rest) = url.split_once("://").unwrap_or(("", ""));
    if rest.is_empty() || rest.ends_with(':') || rest.contains(['/', '?', '#', '@', '\\', '"']) || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("the central server must look like https://sbha.example.com".into());
    }
    let host = crate::kuma::host(&url).unwrap_or_default();
    let near = host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| match ip {
        std::net::IpAddr::V4(a) => a.is_loopback() || a.is_private() || a.is_link_local(),
        std::net::IpAddr::V6(a) => a.is_loopback() || a.segments()[0] & 0xfe00 == 0xfc00,
    });
    match scheme {
        "https" => Ok(url),
        "http" if near => Ok(url),
        "http" => Err("the central server must be reached with https://; http:// is only accepted for addresses in the own network".into()),
        _ => Err("the central server must look like https://sbha.example.com".into()),
    }
}

/// What this computer is on the server. Contains its key, so only
/// administrators can read the file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Identity {
    pub url: String,
    /// As typed in the settings; another name means joining again.
    pub asked: String,
    pub organization: String,
    key: String,
    pub pair: String,
    pub waiting: bool,
    pub removed: bool,
    stream: String,
    applied: Vec<Applied>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Applied {
    id: i64,
    ok: bool,
    error: String,
}

impl Identity {
    fn load(path: &Path) -> Identity {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    fn save(&self, path: &Path) -> Result<(), String> {
        util::write_atomic(path, &serde_json::to_vec_pretty(self).expect("identity serialises"), true)
    }
    fn fits(&self, cfg: &Config) -> bool {
        !self.key.is_empty() && self.url == cfg.server.url && self.asked == cfg.server.organization
    }
}

/// For `sbha status` and the web page.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Info {
    pub configured: bool,
    pub url: String,
    pub organization: String,
    /// "joining", "waiting", "connected" or "removed"
    pub state: String,
    pub pair: String,
    pub queued: usize,
    pub last: Option<Push>,
    pub changes_allowed: bool,
    pub remote_installed: bool,
    pub remote_allowed: bool,
}

pub fn name_of(cfg: &Config) -> String {
    if cfg.agent.name.is_empty() { platform::host_name() } else { cfg.agent.name.clone() }
}

/// Status, answer and clock drift.
fn post(url: &str, key: &str, body: &Value) -> Result<(u16, Value, Option<f64>), String> {
    let mut rq = crate::kuma::agent(Duration::from_secs(25))?.post(url).set("Content-Type", "application/json");
    if !key.is_empty() {
        rq = rq.set("Authorization", &format!("Bearer {key}"));
    }
    // A web address that is checked may be a Kuma one.
    let begin = std::time::SystemTime::now();
    let r = match rq.send_string(&crate::kuma::mask(&body.to_string())) {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => return Err(format!("the central server cannot be reached: {e}")),
    };
    let status = r.status();
    let drift = crate::kuma::drift(&r, begin, std::time::SystemTime::now());
    let mut text = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::Read::take(r.into_reader(), 1 << 20), &mut text);
    match serde_json::from_str::<Value>(&text) {
        Ok(j) if j["ok"] == true || j["key"].is_string() || j["error"].is_string() => Ok((status, j, drift)),
        _ => Err(format!("the server answered HTTP {status} but not like an SBHA server; check the address")),
    }
}

fn said(status: u16, j: &Value) -> String {
    format!("{} (HTTP {status})", cut(j["error"].as_str().unwrap_or("not accepted"), 200))
}

/// Outer error: try again later. Inner error: the server said no.
pub fn join(cfg: &Config, paths: &Paths) -> Result<Result<Identity, String>, String> {
    let body = json!({"organization": cfg.server.organization, "name": name_of(cfg), "os": platform::os_name(), "version": env!("CARGO_PKG_VERSION")});
    let (status, j, _) = post(&format!("{}/api/v1/join", cfg.server.url), "", &body)?;
    let text = |k: &str| cut(j[k].as_str().unwrap_or(""), 200);
    if status != 200 || text("key").is_empty() {
        return if status >= 500 || status == 429 { Err(said(status, &j)) } else { Ok(Err(said(status, &j))) };
    }
    let id = Identity {
        url: cfg.server.url.clone(),
        asked: cfg.server.organization.clone(),
        organization: text("organization"),
        key: text("key"),
        pair: text("pair"),
        waiting: true,
        stream: format!("{:x}", now()),
        ..Default::default()
    };
    id.save(&paths.identity())?;
    Ok(Ok(id))
}

/// Forget the present place on the server, so that the next check joins again.
pub fn forget(paths: &Paths) {
    let _ = std::fs::remove_file(paths.identity());
}

pub fn info(cfg: &Config, paths: &Paths, state: &State) -> Info {
    let on = cfg.server.on();
    let id = Identity::load(&paths.identity());
    let fits = on && id.fits(cfg);
    Info {
        configured: on,
        url: if on { cfg.server.url.clone() } else { String::new() },
        organization: if fits { id.organization.clone() } else { cfg.server.organization.clone() },
        state: match (on, fits, id.removed, id.waiting) {
            (false, ..) => "",
            (_, false, ..) => "joining",
            (_, _, true, _) => "removed",
            (_, _, _, true) => "waiting",
            _ => "connected",
        }
        .into(),
        pair: if fits && id.waiting { id.pair } else { String::new() },
        queued: state.server_queued,
        last: state.server_last.clone().filter(|_| on),
        changes_allowed: cfg.server.allow_changes,
        remote_installed: crate::remote::installed(),
        remote_allowed: cfg.server.allow_remote,
    }
}

pub fn words(i: &Info) -> String {
    match i.state.as_str() {
        "joining" => "not joined yet".into(),
        "waiting" => format!("waiting to be accepted there, code {}", i.pair),
        "removed" => "removed on the server; to join again: sbha setup".into(),
        _ => "connected".into(),
    }
}

// ----------------------------------------------------------------- readings

fn round(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn reading(seq: i64, s: &Snapshot, down: &BTreeMap<String, String>) -> Value {
    let r = &s.results;
    let mut m: Vec<Value> = vec![];
    let mut add = |kind: &str, item: &str, v: Option<f64>| m.extend(v.filter(|v| v.is_finite()).map(|v| json!([kind, item, round(v)])));
    add("cpu", "", r.cpu);
    add("memory", "", r.memory);
    for d in &r.disks {
        add("disk_health", d.key(), d.health_percent);
        add("disk_temp", d.key(), d.data.temperature_c);
        add("disk_wear", d.key(), d.data.wear_percent.map(|w| w as f64));
    }
    for v in &r.volumes {
        add("free_gb", &v.name, Some(v.free_gb));
        add("free_percent", &v.name, Some(v.free_percent));
    }
    json!({"seq": seq, "at": s.at, "verdict": s.verdict, "down": down, "m": m})
}

fn present(s: &Snapshot) -> Value {
    let r = &s.results;
    json!({"at": s.at, "verdict": s.verdict, "checks": r.checks, "disks": r.disks, "cpus": r.cpus, "volumes": r.volumes, "cpu": r.cpu, "memory": r.memory, "free_gb": r.free_gb})
}

// ------------------------------------------------------------ remote limits

/// The whole list of what can be changed from the server: levels, and whether a
/// check runs. Never names, addresses, paths, programs, timing or passwords.
pub fn allowed(path: &str) -> bool {
    let own = ["agent", "kuma", "server", "ui"].contains(&path.split('.').next().unwrap_or(""));
    !own && field(path).is_some_and(|f| f.ui && matches!(f.kind, Kind::Bool | Kind::Num(..) | Kind::Int(..)))
}

fn describe(cfg: &Config, snap: &Snapshot) -> Value {
    let v = cfg.as_value();
    let shared: Vec<Value> = FIELDS
        .iter()
        .filter(|f| allowed(f.path))
        .map(|f| {
            let max = match f.kind {
                Kind::Num(_, b) => json!(b),
                Kind::Int(_, b) => json!(b),
                _ => Value::Null,
            };
            json!({"path": f.path, "label": f.label, "kind": if f.kind == Kind::Bool { "bool" } else { "number" }, "value": show(&v, f), "max": max})
        })
        .collect();
    json!({"shared": shared, "components": limits::describe(cfg, Some(snap))})
}

#[derive(Debug, Clone, Deserialize)]
struct Change {
    id: i64,
    #[serde(default)]
    item: String,
    key: String,
    #[serde(default)]
    value: String,
}

fn change(cfg: &Config, list: &[Change], snap: &Snapshot) -> Result<Config, String> {
    let mut v = cfg.as_value();
    for c in list.iter().filter(|c| c.item.is_empty()) {
        if !allowed(&c.key) {
            return Err(format!("{} cannot be changed from the central server", cut(&c.key, 60)));
        }
        set_text(&mut v, field(&c.key).expect("allowed"), &c.value)?;
    }
    let mut new: Config = v.try_into().map_err(|e: toml::de::Error| e.to_string())?;
    let known = limits::components(cfg, Some(snap));
    for c in list.iter().filter(|c| !c.item.is_empty()) {
        // Only what this computer has: the list must not fill up with inventions.
        let k = known.iter().find(|k| k.id.eq_ignore_ascii_case(&c.item)).ok_or("this computer does not have such a component")?;
        new.set_limit(&k.id, &c.key, &c.value, &k.title)?;
    }
    from_value(new.as_value())
}

/// All together first, because a warning and an alert level that are changed
/// at the same time may only fit together. Otherwise one by one.
fn apply(paths: &Paths, list: &[Change], snap: &Snapshot) -> Vec<Applied> {
    let one = |list: &[Change]| -> Result<(), String> {
        let cfg = Config::load(&paths.config)?;
        if !cfg.server.allow_changes {
            return Err("changes from the central server are switched off on this computer".into());
        }
        change(&cfg, list, snap)?.save(&paths.config)
    };
    let done = |c: &Change, r: Result<(), String>| {
        let what = format!("{}{}{} = {}", cut(&c.item, 80), if c.item.is_empty() { "" } else { " " }, cut(&c.key, 60), cut(&c.value, 20));
        match &r {
            Ok(()) => log(&format!("changed from the central server: {what}")),
            Err(e) => log(&format!("change from the central server refused: {what}: {e}")),
        }
        Applied { id: c.id, ok: r.is_ok(), error: r.err().map(|e| cut(&e, 300)).unwrap_or_default() }
    };
    if one(list).is_ok() {
        return list.iter().map(|c| done(c, Ok(()))).collect();
    }
    list.iter().map(|c| done(c, one(std::slice::from_ref(c)))).collect()
}

// ------------------------------------------------------------------- client

#[derive(Default)]
pub struct Central {
    queue: VecDeque<Value>,
    /// Lines in the queue file.
    stored: usize,
    loaded: bool,
    not_before: i64,
}

impl Central {
    fn file(paths: &Paths) -> PathBuf {
        paths.queue()
    }

    fn load(&mut self, paths: &Paths) {
        if !std::mem::replace(&mut self.loaded, true) {
            let text = std::fs::read_to_string(Self::file(paths)).unwrap_or_default();
            self.queue = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
            self.stored = self.queue.len();
        }
    }

    /// Only what could not be sent touches the disk.
    fn store(&mut self, paths: &Paths, sent: bool) {
        let file = Self::file(paths);
        while self.queue.len() > KEEP {
            self.queue.pop_front();
        }
        if self.queue.is_empty() {
            if self.stored > 0 {
                let _ = std::fs::remove_file(&file);
                self.stored = 0;
            }
            return;
        }
        let result = if sent || self.stored >= KEEP + 500 || self.queue.len() != self.stored + 1 && self.stored < KEEP {
            let text: String = self.queue.iter().map(|v| format!("{v}\n")).collect();
            self.stored = self.queue.len();
            util::write_atomic(&file, text.as_bytes(), true)
        } else {
            self.stored += 1;
            let last = self.queue.back().expect("not empty");
            std::fs::OpenOptions::new().append(true).create(true).open(&file).and_then(|mut f| writeln!(f, "{last}")).map_err(|e| e.to_string())
        };
        if let Err(e) = result {
            log(&format!("unsent readings not saved: {e}"));
        }
    }

    /// After each check. Never stops the checks, whatever happens here.
    pub fn report(&mut self, cfg: &Config, paths: &Paths, state: &mut State, snap: &Snapshot, down: &BTreeMap<String, String>, quiet: bool) {
        self.load(paths);
        if !cfg.server.on() {
            self.queue.clear();
            self.store(paths, true);
            state.server_queued = 0;
            return;
        }
        state.server_seq = snap.at.max(state.server_seq + 1);
        self.queue.push_back(reading(state.server_seq, snap, down));
        let before = self.queue.len();
        let result = if now() < self.not_before { None } else { Some(self.send(cfg, paths, state, snap, quiet)) };
        self.store(paths, self.queue.len() != before);
        state.server_queued = self.queue.len();
        let Some(result) = result else { return };
        let was = state.server_last.as_ref().map_or(true, |p| p.ok);
        match &result {
            Err(e) if was => log(&format!("central server: {e}. The readings are kept.")),
            Ok(()) if !was => log("central server: contact is back"),
            _ => {}
        }
        state.server_last = Some(Push { at: now(), ok: result.is_ok(), up: down.is_empty(), message: String::new(), error: result.err().unwrap_or_default() });
    }

    fn send(&mut self, cfg: &Config, paths: &Paths, state: &mut State, snap: &Snapshot, quiet: bool) -> Result<(), String> {
        let file = paths.identity();
        let mut id = Identity::load(&file);
        if !id.fits(cfg) {
            // Asking for a name that does not exist every few minutes helps nobody.
            id = join(cfg, paths)?.map_err(|e| {
                self.not_before = now() + 1800;
                e
            })?;
            log(&format!("joined the organization {:?} on the central server; an administrator there must accept this computer (code {})", id.organization, id.pair));
        }
        if id.removed {
            return Err("this computer was removed on the server. To join again: sbha setup".into());
        }
        let url = format!("{}/api/v1/report", cfg.server.url);
        let mut cfg = cfg.clone();
        // While waiting nothing is stored there, so only ask.
        let mut probe = id.waiting;
        let mut again = false;
        loop {
            let n = if probe { 0 } else { self.queue.len().min(BATCH) };
            let last = !probe && n == self.queue.len();
            let mut body = json!({
                "v": 1, "version": env!("CARGO_PKG_VERSION"), "os": platform::os_name(), "name": name_of(&cfg), "sent_at": now(), "interval": cfg.agent.interval_seconds,
                "quiet": quiet || !last, "stream": id.stream, "readings": self.queue.iter().take(n).collect::<Vec<_>>(), "remote_limits": cfg.server.allow_changes, "applied": id.applied,
            });
            if last {
                body["now"] = present(snap);
                body["limits"] = describe(&cfg, snap);
                body["remote"] = crate::remote::tell(&cfg, &id.key);
            }
            let (status, j, drift) = post(&url, &id.key, &body)?;
            state.drift = drift.map(|d| (d, now())).or(state.drift);
            match status {
                200 => {}
                401 => {
                    id.removed = true;
                    id.save(&file)?;
                    return Err(said(status, &j));
                }
                400 | 413 => {
                    // Sending the same again would fail for ever.
                    self.queue.drain(..n);
                    return Err(said(status, &j));
                }
                _ => return Err(said(status, &j)),
            }
            let waiting = j["waiting"] == true;
            if waiting != id.waiting || !id.applied.is_empty() {
                if !waiting && id.waiting {
                    log(&format!("the organization {:?} accepted this computer", id.organization));
                }
                id.waiting = waiting;
                id.applied.clear();
                id.save(&file)?;
            }
            if waiting {
                return Ok(());
            }
            self.queue.drain(..n);
            if std::mem::take(&mut probe) || !last {
                continue;
            }
            crate::remote::follow(&cfg, &j["remote"]);
            let list: Vec<Change> = j["changes"].as_array().into_iter().flatten().filter_map(|c| serde_json::from_value(c.clone()).ok()).take(100).collect();
            if list.is_empty() || std::mem::replace(&mut again, true) {
                return Ok(());
            }
            id.applied = apply(paths, &list, snap);
            id.save(&file)?;
            // Tell the result at once, so that the page there shows it.
            cfg = Config::load(&paths.config)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::{Results, VolumeInfo};
    use std::sync::{Arc, Mutex};

    #[test]
    fn addresses() {
        assert_eq!(normalise_url(" sbha.example.com/ ").unwrap(), "https://sbha.example.com");
        assert_eq!(normalise_url("http://192.168.1.5:8080").unwrap(), "http://192.168.1.5:8080");
        for bad in ["", "http://sbha.example.com", "http://8.8.8.8", "ftp://x", "https://a/b", "https://u:p@h", "https://", "a b"] {
            assert!(normalise_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_server_can_change_limits_and_nothing_else() {
        for yes in ["disk_health.critical_percent", "cpu.enabled", "disk_free.warn_gb", "antivirus.critical"] {
            assert!(allowed(yes), "{yes}");
        }
        let no = ["agent.name", "agent.interval_seconds", "agent.active_hours_enabled", "kuma.url", "kuma.silence_grace_hours", "server.url", "server.allow_changes", "server.allow_remote", "ui.enabled", "ui.bind", "ui.password", "ui.token", "disk_health.smartctl_path", "backup.path", "http.names", "services.names", "ports.names", "clock.url", "lan.dns_host", "disk_free.exclude", "internet.targets", "nothing", ""];
        for n in no {
            assert!(!allowed(n), "{n}");
        }
        let c = |item: &str, key: &str, value: &str| vec![Change { id: 1, item: item.into(), key: key.into(), value: value.into() }];
        let s = Snapshot::default();
        assert!(change(&Config::default(), &c("", "ui.password", "x"), &s).is_err());
        assert!(change(&Config::default(), &c("disk:unknown", "warn", "5"), &s).is_err());
        assert_eq!(change(&Config::default(), &c("", "cpu.warn_percent", "70"), &s).unwrap().cpu.warn_percent, 70.0);
    }

    type Log = Arc<Mutex<Vec<(String, String, Value)>>>;

    /// A server that answers from a list and remembers what it was asked.
    fn server(answers: Vec<(u16, Value)>) -> (String, Log) {
        let s = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}", s.server_addr());
        let seen: Log = Default::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for (code, body) in answers {
                let Ok(mut rq) = s.recv() else { return };
                let mut t = String::new();
                let _ = rq.as_reader().read_to_string(&mut t);
                let auth = rq.headers().iter().find(|h| h.field.equiv("Authorization")).map(|h| h.value.to_string()).unwrap_or_default();
                log.lock().unwrap().push((rq.url().into(), auth, serde_json::from_str(&t).unwrap_or_default()));
                let _ = rq.respond(tiny_http::Response::from_string(body.to_string()).with_status_code(code));
            }
        });
        (url, seen)
    }

    fn place(name: &str, url: &str) -> (Paths, Config) {
        let dir = std::env::temp_dir().join(format!("sbha-central-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Config::default();
        c.server.url = url.into();
        c.server.organization = "Acme".into();
        let p = Paths { config: dir.join("config.toml") };
        c.save(&p.config).unwrap();
        (p, c)
    }

    fn snap(at: i64) -> Snapshot {
        let volumes = vec![VolumeInfo { name: "C:".into(), total_gb: 100.0, free_gb: 40.04, free_percent: 40.04, read_only: false }];
        Snapshot { at, verdict: "HEALTHY".into(), results: Results { cpu: Some(12.34), volumes, ..Default::default() }, ..Default::default() }
    }

    #[test]
    fn joins_waits_then_sends_everything_kept_and_takes_over_limits() {
        let ok = |more: Value| (200, more);
        let changes = json!([{"id": 7, "item": "", "key": "cpu.warn_percent", "value": "96"}, {"id": 8, "item": "", "key": "cpu.critical_percent", "value": "98"}, {"id": 9, "item": "", "key": "kuma.url", "value": "https://evil/api/push/x"}]);
        let (url, seen) = server(vec![
            ok(json!({"organization": "ACME", "key": "KEY", "pair": "AA-11"})),
            ok(json!({"ok": true, "waiting": true})),
            ok(json!({"ok": true, "waiting": true})),
            ok(json!({"ok": true, "changes": []})),
            ok(json!({"ok": true, "changes": changes})),
            ok(json!({"ok": true, "changes": []})),
        ]);
        let (p, c) = place("join", &url);
        let (mut a, mut st) = (Central::default(), State::default());
        let down = BTreeMap::from([("cpu".to_string(), "CPU 99%".to_string())]);
        a.report(&c, &p, &mut st, &snap(100), &down, false);
        assert_eq!((info(&c, &p, &st).state.as_str(), info(&c, &p, &st).pair.as_str(), st.server_queued), ("waiting", "AA-11", 1));
        // The agent restarts: nothing is forgotten, also with a clock that went back.
        let mut a = Central::default();
        a.report(&c, &p, &mut st, &snap(90), &Default::default(), false);
        assert_eq!(st.server_queued, 2);
        a.report(&c, &p, &mut st, &snap(200), &Default::default(), true);
        assert_eq!((info(&c, &p, &st).state.as_str(), st.server_queued), ("connected", 0));
        assert!(!p.queue().exists());

        let s = seen.lock().unwrap();
        assert_eq!((s.len(), s[0].0.as_str(), s[4].1.as_str()), (6, "/api/v1/join", "Bearer KEY"));
        assert!(s[1].2["now"].is_null() && s[1].2["readings"] == json!([]));
        let r = &s[4].2["readings"];
        assert_eq!((r[0]["seq"].clone(), r[1]["seq"].clone(), r[2]["seq"].clone()), (json!(100), json!(101), json!(200)));
        assert_eq!(r[0]["down"]["cpu"], "CPU 99%");
        assert_eq!(r[2]["m"], json!([["cpu", "", 12.3], ["free_gb", "C:", 40.0], ["free_percent", "C:", 40.0]]));
        assert!(s[4].2["quiet"] == true && s[4].2["limits"]["shared"].as_array().unwrap().len() > 30);
        // One bad wish does not stop the good ones.
        let done: Vec<bool> = s[5].2["applied"].as_array().unwrap().iter().map(|a| a["ok"] == true).collect();
        assert_eq!(done, [false, true, false], "96 does not fit under the old alert level of 95");
        let now = Config::load(&p.config).unwrap();
        assert!(now.cpu.critical_percent == 98.0 && now.kuma.url.is_empty());
        let _ = std::fs::remove_dir_all(p.config.parent().unwrap()); // a virus scanner may hold it
    }

    #[test]
    fn levels_changed_together_are_checked_together() {
        let (p, _) = place("both", "http://127.0.0.1:9");
        let c = |id: i64, key: &str, v: &str| Change { id, item: String::new(), key: key.into(), value: v.into() };
        let r = apply(&p, &[c(1, "cpu.warn_percent", "96"), c(2, "cpu.critical_percent", "98")], &Snapshot::default());
        assert!(r.iter().all(|a| a.ok));
        let mut cfg = Config::load(&p.config).unwrap();
        cfg.server.allow_changes = false;
        cfg.save(&p.config).unwrap();
        assert!(!apply(&p, &[c(3, "cpu.warn_percent", "50")], &Snapshot::default())[0].ok);
        assert_eq!(Config::load(&p.config).unwrap(), cfg);
        let _ = std::fs::remove_dir_all(p.config.parent().unwrap()); // a virus scanner may hold it
    }

    #[test]
    fn an_unknown_organization_and_a_removed_computer() {
        let no = json!({"error": "There is no organization"});
        let (url, seen) = server(vec![(404, no), (200, json!({"organization": "Acme", "key": "K", "pair": "P"})), (401, json!({"error": "removed"}))]);
        let (p, c) = place("gone", &url);
        let (mut a, mut st) = (Central::default(), State::default());
        for at in [1, 2] {
            a.report(&c, &p, &mut st, &snap(at), &Default::default(), false);
        }
        assert_eq!(seen.lock().unwrap().len(), 1, "does not ask again at once");
        assert!(st.server_last.as_ref().unwrap().error.contains("no organization"));
        let mut a = Central::default();
        for at in [3, 4] {
            a.report(&c, &p, &mut st, &snap(at), &Default::default(), false);
        }
        assert_eq!(info(&c, &p, &st).state, "removed");
        assert_eq!((seen.lock().unwrap().len(), st.server_queued), (3, 4));
        // The key never goes to another server.
        let mut other = c.clone();
        other.server.url = "https://other.example".into();
        assert!(!Identity::load(&p.identity()).fits(&other));
        let _ = std::fs::remove_dir_all(p.config.parent().unwrap()); // a virus scanner may hold it
    }

    #[test]
    fn a_long_time_without_contact_stays_within_the_limit() {
        // Nothing listens on this port.
        let (p, c) = place("long", "http://127.0.0.1:9");
        let mut a = Central { loaded: true, not_before: i64::MAX, ..Default::default() };
        let mut st = State::default();
        for at in 0..KEEP as i64 + 700 {
            a.report(&c, &p, &mut st, &snap(at + 1), &Default::default(), false);
        }
        assert_eq!(st.server_queued, KEEP);
        let mut b = Central::default();
        b.load(&p);
        while b.queue.len() > KEEP {
            b.queue.pop_front();
        }
        assert_eq!((b.queue.len(), b.queue.back().unwrap()["seq"].clone()), (KEEP, json!(KEEP + 700)));
        let _ = std::fs::remove_dir_all(p.config.parent().unwrap()); // a virus scanner may hold it
    }
}
