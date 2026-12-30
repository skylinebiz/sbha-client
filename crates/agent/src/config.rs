//! Configuration: one TOML file, plus a single table (`FIELDS`) that drives the
//! command-line flags, the interactive prompts and the web form, so all three
//! always offer exactly the same settings.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use toml::Value;

macro_rules! section {
    ($name:ident { $($field:ident : $ty:ty = $default:expr),* $(,)? }) => {
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(default)]
        pub struct $name { $(pub $field: $ty),* }
        impl Default for $name {
            fn default() -> Self { $name { $($field: $default),* } }
        }
    };
}

section!(Agent {
    name: String = String::new(),
    interval_seconds: u64 = 300,
    fail_cycles: u32 = 3,
    pass_cycles: u32 = 2,
    active_hours_enabled: bool = false,
    active_start: String = "09:00".into(),
    active_end: String = "22:00".into(),
});
section!(Kuma {
    url: String = String::new(),
    silence_grace_hours: u64 = 72,
});
section!(Central {
    url: String = crate::central::DEFAULT_URL.into(),
    organization: String = String::new(),
    allow_changes: bool = true,
    allow_remote: bool = true,
});

impl Central {
    /// Without an organization SBHA works alone.
    pub fn on(&self) -> bool {
        !self.url.is_empty() && !self.organization.is_empty()
    }
}

section!(DiskHealth {
    enabled: bool = true,
    critical_percent: f64 = 25.0,
    warn_percent: f64 = 50.0,
    strict: bool = false,
    temperature_enabled: bool = true,
    temperature_warn_c: f64 = 50.0,
    temperature_critical_c: f64 = 60.0,
    smart_required: bool = false,
    smartctl_path: String = String::new(),
});
section!(DiskFree {
    enabled: bool = true,
    critical_percent: f64 = 10.0,
    critical_gb: f64 = 20.0,
    warn_percent: f64 = 15.0,
    warn_gb: f64 = 50.0,
    exclude: Vec<String> = Vec::new(),
});
section!(Toggle { enabled: bool = true });
section!(Cpu { enabled: bool = true, warn_percent: f64 = 85.0, critical_percent: f64 = 95.0 });
section!(Memory { enabled: bool = true, warn_percent: f64 = 85.0, critical_percent: f64 = 95.0 });
section!(Swap { enabled: bool = true, warn_percent: f64 = 50.0, critical_percent: f64 = 80.0 });
section!(SystemTemp { enabled: bool = true, warn_c: f64 = 80.0, critical_c: f64 = 95.0 });
section!(Backup {
    enabled: bool = false,
    path: String = String::new(),
    warn_hours: f64 = 20.0,
    critical_hours: f64 = 26.0,
});
section!(Clock {
    enabled: bool = true,
    url: String = String::new(),
    warn_seconds: f64 = 60.0,
    critical_seconds: f64 = 300.0,
});
section!(PendingReboot { enabled: bool = true, critical_after_days: u64 = 0 });
section!(Antivirus {
    enabled: bool = true,
    max_signature_age_days: f64 = 7.0,
    critical: bool = false,
});
section!(Ups { enabled: bool = true, warn_percent: f64 = 50.0, critical_percent: f64 = 30.0 });
section!(NameList { enabled: bool = true, names: Vec<String> = Vec::new() });
section!(Lan { enabled: bool = false, critical: bool = false, dns_host: String = String::new() });
section!(Internet {
    enabled: bool = true,
    targets: Vec<String> = vec!["1.1.1.1:443".into(), "8.8.8.8:53".into()],
});
section!(Ui {
    enabled: bool = true,
    bind: String = "127.0.0.1:9717".into(),
    password: String = String::new(),
    token: String = String::new(),
});

impl Backup {
    pub fn paths(&self) -> Vec<&str> {
        self.path.split(';').map(str::trim).filter(|p| !p.is_empty()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub agent: Agent,
    pub kuma: Kuma,
    pub server: Central,
    pub disk_health: DiskHealth,
    pub disk_free: DiskFree,
    pub volume_writable: Toggle,
    pub cpu: Cpu,
    pub memory: Memory,
    pub swap: Swap,
    pub system_temperature: SystemTemp,
    pub backup: Backup,
    pub clock: Clock,
    pub pending_reboot: PendingReboot,
    pub antivirus: Antivirus,
    pub ups: Ups,
    pub processes: NameList,
    pub services: NameList,
    pub ports: NameList,
    pub http: NameList,
    pub lan: Lan,
    pub internet: Internet,
    pub unexpected_reboot: Toggle,
    pub ui: Ui,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<crate::limits::Limit>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Bool,
    Num(f64, f64),
    Int(i64, i64),
    Text,
    Secret,
    /// Typed as a password, kept as a hash.
    Password,
    List,
}

pub struct Field {
    pub path: &'static str,
    pub flag: &'static str,
    pub kind: Kind,
    pub group: usize,
    pub label: &'static str,
    /// Whether the web UI may change it. Settings that decide which program the
    /// service runs, or who may reach the UI, can only be changed by an
    /// administrator through the CLI or the file.
    pub ui: bool,
}

pub const GROUPS: [&str; 5] = [
    "Name, central server and Uptime Kuma",
    "Hard disk health",
    "System",
    "Services and backup",
    "Advanced",
];

const fn f(path: &'static str, flag: &'static str, kind: Kind, group: usize, label: &'static str) -> Field {
    Field { path, flag, kind, group, label, ui: true }
}
const fn admin(path: &'static str, flag: &'static str, kind: Kind, group: usize, label: &'static str) -> Field {
    Field { path, flag, kind, group, label, ui: false }
}

const PCT: Kind = Kind::Num(0.0, 100.0);
const DEG: Kind = Kind::Num(1.0, 150.0);
const BIG: Kind = Kind::Num(0.0, 1.0e9);

pub const FIELDS: &[Field] = &[
    f("agent.name", "name", Kind::Text, 0, "Name of this computer (empty = its network name)"),
    f("server.url", "server-url", Kind::Text, 0, "Central server"),
    f("server.organization", "organization", Kind::Text, 0, "Organization on the central server (empty = no central server)"),
    f("server.allow_changes", "server-changes", Kind::Bool, 0, "Limits may be changed from the central server"),
    f("server.allow_remote", "remote-control", Kind::Bool, 0, "Administrators of the organization may control this computer"),
    f("kuma.url", "kuma-url", Kind::Secret, 0, "Uptime Kuma push URL"),
    f("kuma.silence_grace_hours", "silence-grace-hours", Kind::Int(48, 72), 0, "Hours of silence before Kuma alerts (48-72)"),
    f("disk_health.enabled", "disk-health", Kind::Bool, 1, "Check hard disk health"),
    f("disk_health.critical_percent", "disk-health-min-percent", PCT, 1, "Alert when disk health is below (%)"),
    f("disk_health.warn_percent", "disk-health-warn-percent", PCT, 1, "Warn when disk health is below (%)"),
    f("disk_health.strict", "disk-health-strict", Kind::Bool, 1, "Stricter health calculation (for servers)"),
    f("disk_health.smart_required", "smart-required", Kind::Bool, 1, "Alert if disk health cannot be read"),
    f("disk_health.temperature_enabled", "disk-temp", Kind::Bool, 1, "Check disk temperature"),
    f("disk_health.temperature_warn_c", "disk-temp-warn", DEG, 1, "Warn at disk temperature (C)"),
    f("disk_health.temperature_critical_c", "disk-temp-critical", DEG, 1, "Alert at disk temperature (C)"),
    f("disk_free.enabled", "disk-free", Kind::Bool, 1, "Check free disk space"),
    f("disk_free.critical_percent", "disk-free-min-percent", PCT, 1, "Alert when free space is below (%)"),
    f("disk_free.critical_gb", "disk-free-min-gb", BIG, 1, "Alert when free space is below (GB)"),
    f("disk_free.warn_percent", "disk-free-warn-percent", PCT, 1, "Warn when free space is below (%)"),
    f("disk_free.warn_gb", "disk-free-warn-gb", BIG, 1, "Warn when free space is below (GB)"),
    f("disk_free.exclude", "disk-free-exclude", Kind::List, 1, "Volumes to ignore (comma separated, for example E:)"),
    f("volume_writable.enabled", "volume-writable", Kind::Bool, 1, "Alert when a volume becomes read-only"),
    f("cpu.enabled", "cpu", Kind::Bool, 2, "Check sustained CPU use"),
    f("cpu.warn_percent", "cpu-warn", PCT, 2, "Warn at CPU (%)"),
    f("cpu.critical_percent", "cpu-critical", PCT, 2, "Alert at CPU (%)"),
    f("memory.enabled", "memory", Kind::Bool, 2, "Check memory use"),
    f("memory.warn_percent", "memory-warn", PCT, 2, "Warn at memory (%)"),
    f("memory.critical_percent", "memory-critical", PCT, 2, "Alert at memory (%)"),
    f("swap.enabled", "swap", Kind::Bool, 2, "Check pagefile / swap use"),
    f("swap.warn_percent", "swap-warn", PCT, 2, "Warn at pagefile use (%)"),
    f("swap.critical_percent", "swap-critical", PCT, 2, "Alert at pagefile use (%)"),
    f("system_temperature.enabled", "system-temp", Kind::Bool, 2, "Check system temperature (Linux only)"),
    f("system_temperature.warn_c", "system-temp-warn", DEG, 2, "Warn at system temperature (C)"),
    f("system_temperature.critical_c", "system-temp-critical", DEG, 2, "Alert at system temperature (C)"),
    f("clock.enabled", "clock", Kind::Bool, 2, "Check for a wrong clock"),
    f("clock.warn_seconds", "clock-warn", BIG, 2, "Warn when the clock is off by (seconds)"),
    f("clock.critical_seconds", "clock-critical", BIG, 2, "Alert when the clock is off by (seconds)"),
    f("pending_reboot.enabled", "pending-reboot", Kind::Bool, 2, "Check for a pending reboot"),
    f("pending_reboot.critical_after_days", "pending-reboot-critical-days", Kind::Int(0, 3650), 2, "Alert when a reboot is pending for (days, 0 = never)"),
    f("antivirus.enabled", "antivirus", Kind::Bool, 2, "Check the antivirus (any product)"),
    f("antivirus.max_signature_age_days", "antivirus-max-age-days", BIG, 2, "Windows Defender: oldest acceptable virus definitions (days)"),
    f("antivirus.critical", "antivirus-critical", Kind::Bool, 2, "Alert (not only warn) on antivirus problems"),
    f("ups.enabled", "ups", Kind::Bool, 2, "Check UPS / battery"),
    f("ups.warn_percent", "ups-warn", PCT, 2, "Warn when on battery below (%)"),
    f("ups.critical_percent", "ups-critical", PCT, 2, "Alert when on battery below (%)"),
    f("unexpected_reboot.enabled", "unexpected-reboot", Kind::Bool, 2, "Report unexpected reboots"),
    f("processes.enabled", "process-check", Kind::Bool, 3, "Check required programs"),
    f("processes.names", "processes", Kind::List, 3, "Programs that must be running (comma separated)"),
    f("services.enabled", "service-check", Kind::Bool, 3, "Check required Windows services"),
    f("services.names", "services", Kind::List, 3, "Windows services that must be running (comma separated)"),
    f("ports.enabled", "port-check", Kind::Bool, 3, "Check required network ports"),
    f("ports.names", "ports", Kind::List, 3, "Ports that must be open (for example 3306, 192.168.1.5:80)"),
    f("http.enabled", "http-check", Kind::Bool, 3, "Check required web addresses"),
    f("http.names", "http-urls", Kind::List, 3, "Web addresses that must respond (comma separated)"),
    f("backup.enabled", "backup", Kind::Bool, 3, "Check backup freshness"),
    f("backup.path", "backup-path", Kind::Text, 3, "Backup files or folders (separate several with ;)"),
    f("backup.warn_hours", "backup-warn-hours", BIG, 3, "Warn when the newest backup is older than (hours)"),
    f("backup.critical_hours", "backup-critical-hours", BIG, 3, "Alert when the newest backup is older than (hours)"),
    f("agent.interval_seconds", "interval", Kind::Int(20, 3600), 4, "Seconds between checks"),
    f("agent.fail_cycles", "fail-cycles", Kind::Int(1, 100), 4, "Failures in a row before alerting"),
    f("agent.pass_cycles", "pass-cycles", Kind::Int(1, 100), 4, "Passes in a row before recovering"),
    f("agent.active_hours_enabled", "active-hours", Kind::Bool, 4, "Only send failure alerts during active hours"),
    f("agent.active_start", "active-start", Kind::Text, 4, "Active hours start (HH:MM)"),
    f("agent.active_end", "active-end", Kind::Text, 4, "Active hours end (HH:MM)"),
    f("clock.url", "clock-url", Kind::Text, 4, "Web address to compare the clock with (empty = Uptime Kuma)"),
    f("lan.enabled", "lan", Kind::Bool, 4, "Check the local gateway and DNS"),
    f("lan.critical", "lan-critical", Kind::Bool, 4, "Alert (not only warn) on gateway or DNS failure"),
    f("lan.dns_host", "dns-host", Kind::Text, 4, "Name to look up for the DNS check (empty = Kuma server)"),
    f("internet.enabled", "internet", Kind::Bool, 4, "Report internet connectivity (never alerts)"),
    f("internet.targets", "internet-targets", Kind::List, 4, "Addresses for the internet check"),
    admin("disk_health.smartctl_path", "smartctl-path", Kind::Text, 4, "Different smartctl program (empty = bundled)"),
    admin("ui.enabled", "ui", Kind::Bool, 4, "Local web page"),
    admin("ui.bind", "ui-bind", Kind::Text, 4, "Local web page address"),
    admin("ui.password", "ui-password", Kind::Password, 4, "Local web page password for changing settings"),
    admin("ui.token", "ui-token", Kind::Secret, 4, "Token needed even to look at the web page (empty = none)"),
];

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let cfg: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        // Notepad on older Windows saves UTF-8 with a byte-order mark.
        Config::parse(text.trim_start_matches('\u{feff}')).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn to_toml(&self) -> String {
        let body = toml::to_string_pretty(self).expect("config always serialises");
        format!(
            "# SkylineBiz Health Agent (SBHA) configuration.\n\
             # Changes apply at the next check cycle; no restart needed.\n\
             # Every setting is explained in examples/config.example.toml.\n\
             # kuma.url contains a secret token: do not share this file.\n\n{body}"
        )
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        crate::util::write_atomic(path, self.to_toml().as_bytes(), true)
    }

    pub fn validate(&self) -> Result<(), String> {
        let v = self.as_value();
        for field in FIELDS {
            let val = lookup(&v, field.path).ok_or_else(|| format!("missing setting {}", field.path))?;
            let (lo, hi) = match field.kind {
                Kind::Num(a, b) => (a, b),
                Kind::Int(a, b) => (a as f64, b as f64),
                _ => continue,
            };
            let n = val.as_float().or(val.as_integer().map(|i| i as f64)).unwrap_or(f64::NAN);
            if !(n >= lo && n <= hi) {
                return Err(format!("{} must be between {lo} and {hi} (it is {n})", field.path));
            }
        }
        let low = |name: &str, warn: f64, crit: f64| {
            (crit <= warn).then_some(()).ok_or(format!("{name}: the alert level ({crit}) must not be above the warning level ({warn})"))
        };
        let high = |name: &str, warn: f64, crit: f64| {
            (crit >= warn).then_some(()).ok_or(format!("{name}: the alert level ({crit}) must not be below the warning level ({warn})"))
        };
        low("disk_health", self.disk_health.warn_percent, self.disk_health.critical_percent)?;
        low("ups", self.ups.warn_percent, self.ups.critical_percent)?;
        high("disk_health temperature", self.disk_health.temperature_warn_c, self.disk_health.temperature_critical_c)?;
        high("cpu", self.cpu.warn_percent, self.cpu.critical_percent)?;
        high("memory", self.memory.warn_percent, self.memory.critical_percent)?;
        high("swap", self.swap.warn_percent, self.swap.critical_percent)?;
        high("system_temperature", self.system_temperature.warn_c, self.system_temperature.critical_c)?;
        high("backup", self.backup.warn_hours, self.backup.critical_hours)?;
        high("clock", self.clock.warn_seconds, self.clock.critical_seconds)?;
        // Free-space warn levels are deliberately not cross-checked: raising only
        // the minimum (for example --disk-free-min-gb 100) must just work.
        if !self.kuma.url.is_empty() {
            crate::kuma::normalise_url(&self.kuma.url)?;
        }
        if !self.server.url.is_empty() && crate::central::normalise_url(&self.server.url)? != self.server.url {
            return Err("server.url must look like https://sbha.example.com".into());
        }
        for t in [&self.agent.active_start, &self.agent.active_end] {
            crate::util::parse_hhmm(t).ok_or(format!("active hours must look like 09:00 (found {t:?})"))?;
        }
        self.ui.bind.parse::<std::net::SocketAddr>().map_err(|_| format!("ui.bind must look like 127.0.0.1:9717 (found {:?})", self.ui.bind))?;
        if !self.ui.password.is_empty() && !crate::password::valid(&self.ui.password) {
            return Err("ui.password must not be typed into the file; use \"sbha set-password\"".into());
        }
        for p in &self.ports.names {
            crate::checks::port_target(p).ok_or(format!("ports: {p:?} is not a port or host:port"))?;
        }
        for u in self.http.names.iter().chain(Some(&self.clock.url).filter(|u| !u.is_empty())) {
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                return Err(format!("web address {u:?} must start with http:// or https://"));
            }
        }
        self.validate_limits()?;
        if self.backup.enabled && self.backup.paths().is_empty() {
            return Err("backup: set a backup file or folder before turning the backup check on".into());
        }
        Ok(())
    }

    pub fn as_value(&self) -> Value {
        Value::try_from(self).expect("config always serialises")
    }

    /// Kuma "Heartbeat Interval" that matches the configured grace period.
    pub fn kuma_heartbeat_interval(&self) -> u64 {
        self.kuma.silence_grace_hours * 3600
    }
}

pub fn lookup<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |v, key| v.get(key))
}

pub fn field(path: &str) -> Option<&'static Field> {
    FIELDS.iter().find(|f| f.path == path)
}

/// Human-readable current value. Secrets are never returned.
pub fn show(v: &Value, field: &Field) -> String {
    match (field.kind, lookup(v, field.path)) {
        (Kind::Secret | Kind::Password, Some(Value::String(s))) if s.is_empty() => "not set".into(),
        (Kind::Secret, Some(Value::String(s))) if field.path == "kuma.url" => crate::kuma::mask(s),
        (Kind::Secret | Kind::Password, _) => "set (hidden)".into(),
        (_, Some(Value::Boolean(b))) => if *b { "yes" } else { "no" }.into(),
        (_, Some(Value::Array(a))) => a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "),
        (_, Some(Value::String(s))) => s.clone(),
        (_, Some(Value::Float(x))) => crate::util::num(*x),
        (_, Some(x)) => x.to_string(),
        (_, None) => String::new(),
    }
}

/// Set one field from text typed by a person (flag, prompt or web form).
pub fn set_text(v: &mut Value, field: &Field, text: &str) -> Result<(), String> {
    let text = text.trim();
    let bad = |want: &str| format!("{}: expected {want}, got {text:?}", field.label);
    let new = match field.kind {
        Kind::Bool => Value::Boolean(match text.to_ascii_lowercase().as_str() {
            "y" | "yes" | "true" | "on" | "1" => true,
            "n" | "no" | "false" | "off" | "0" => false,
            _ => return Err(bad("yes or no")),
        }),
        Kind::Num(lo, hi) => {
            let n: f64 = text.trim_end_matches('%').trim().parse().map_err(|_| bad("a number"))?;
            if !(n >= lo && n <= hi) {
                return Err(bad(&format!("a number from {lo} to {hi}")));
            }
            Value::Float(n)
        }
        Kind::Int(lo, hi) => {
            let n: i64 = text.parse().map_err(|_| bad("a whole number"))?;
            if n < lo || n > hi {
                return Err(bad(&format!("a whole number from {lo} to {hi}")));
            }
            Value::Integer(n)
        }
        Kind::Secret if field.path == "kuma.url" && !text.is_empty() => Value::String(crate::kuma::normalise_url(text)?),
        Kind::Text if field.path == "server.url" && !text.is_empty() => Value::String(crate::central::normalise_url(text)?),
        Kind::Text if field.path == "server.organization" => Value::String(text.split_whitespace().collect::<Vec<_>>().join(" ")),
        Kind::Password if !text.is_empty() => Value::String(crate::password::create(text)?),
        Kind::Text | Kind::Secret | Kind::Password => Value::String(text.to_string()),
        Kind::List => Value::Array(
            text.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| Value::String(s.into())).collect(),
        ),
    };
    let (section, key) = field.path.split_once('.').expect("field paths have a section");
    v.get_mut(section).and_then(|s| s.as_table_mut()).expect("known section").insert(key.into(), new);
    Ok(())
}

pub fn from_value(v: Value) -> Result<Config, String> {
    let cfg: Config = v.try_into().map_err(|e: toml::de::Error| e.to_string())?;
    cfg.validate()?;
    Ok(cfg)
}

/// Keys in the file that SBHA does not know, usually typing mistakes.
pub fn unknown_keys(text: &str) -> Vec<String> {
    let Ok(Value::Table(file)) = text.trim_start_matches('\u{feff}').parse::<Value>() else { return vec![] };
    let known = Config::default().as_value();
    let mut out = vec![];
    for (section, body) in &file {
        if let ("limits", Value::Array(a)) = (section.as_str(), body) {
            let keys = a.iter().filter_map(Value::as_table).flat_map(|t| t.keys());
            out.extend(keys.filter(|k| !crate::limits::KEYS.contains(&k.as_str())).map(|k| format!("limits.{k}")));
            continue;
        }
        match (known.get(section), body) {
            (None, _) => out.push(section.clone()),
            (Some(k), Value::Table(t)) => {
                out.extend(t.keys().filter(|key| k.get(key.as_str()).is_none()).map(|key| format!("{section}.{key}")))
            }
            _ => {}
        }
    }
    out
}

/// Version 0.1.0 used its own health formula with limits 80/90. On the Hard
/// Disk Sentinel scale these would report every moderately used SSD as failing.
/// Limits that somebody chose deliberately are kept. True: something changed.
pub fn upgrade_health_limits(text: &str, cfg: &mut Config) -> bool {
    let Ok(v) = text.trim_start_matches('\u{feff}').parse::<Value>() else { return false };
    let old = v.get("disk_health").is_some_and(|d| d.get("strict").is_none());
    let h = &mut cfg.disk_health;
    let untouched = (h.critical_percent, h.warn_percent) == (80.0, 90.0);
    if old && untouched {
        let new = DiskHealth::default();
        (h.critical_percent, h.warn_percent) = (new.critical_percent, new.warn_percent);
    }
    old && untouched
}

pub fn default_path() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| "C:\\ProgramData".into());
        base.join("SBHA").join("config.toml")
    }
    #[cfg(not(windows))]
    {
        if crate::platform::is_admin() && cfg!(target_os = "macos") {
            return "/Library/Application Support/SBHA/config.toml".into();
        }
        if crate::platform::is_admin() {
            return "/etc/sbha/config.toml".into();
        }
        let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into())).join(".config")
        });
        base.join("sbha").join("config.toml")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_specification() {
        let c = Config::default();
        c.validate().unwrap();
        assert_eq!(c.agent.interval_seconds, 300);
        assert_eq!((c.agent.fail_cycles, c.agent.pass_cycles), (3, 2));
        assert_eq!((c.disk_health.critical_percent, c.disk_health.warn_percent), (25.0, 50.0));
        assert_eq!((c.disk_health.temperature_warn_c, c.disk_health.temperature_critical_c), (50.0, 60.0));
        assert_eq!((c.disk_free.critical_percent, c.disk_free.critical_gb), (10.0, 20.0));
        assert_eq!((c.disk_free.warn_percent, c.disk_free.warn_gb), (15.0, 50.0));
        assert_eq!((c.clock.warn_seconds, c.clock.critical_seconds), (60.0, 300.0));
        assert_eq!((c.ups.warn_percent, c.ups.critical_percent), (50.0, 30.0));
        assert!(!c.backup.enabled && !c.lan.enabled && !c.agent.active_hours_enabled && !c.disk_health.smart_required);
        assert_eq!(c.ui.bind, "127.0.0.1:9717");
    }

    #[test]
    fn grace_converts_to_kuma_interval() {
        let mut c = Config::default();
        assert_eq!(c.kuma_heartbeat_interval(), 259_200);
        c.kuma.silence_grace_hours = 48;
        assert_eq!(c.kuma_heartbeat_interval(), 172_800);
        c.kuma.silence_grace_hours = 24;
        assert!(c.validate().is_err());
    }

    #[test]
    fn round_trips_and_accepts_partial_files() {
        let mut c = Config::default();
        c.agent.name = "Jaipur \"Store\" 1".into();
        c.backup.path = r"D:\Backups\daily".into();
        c.ports.names = vec!["3306".into()];
        c.set_limit("disk:X", "warn", "40", "Disk X").unwrap();
        assert_eq!(Config::parse(&c.to_toml()).unwrap(), c);
        let p = Config::parse("[disk_free]\ncritical_gb = 100\n").unwrap();
        assert_eq!((p.disk_free.critical_gb, p.disk_free.critical_percent), (100.0, 10.0));
        assert_eq!(unknown_keys("[cpu]\nwarn_precent = 3\n[nope]\n"), ["cpu.warn_precent", "nope"]);
    }

    #[test]
    fn old_default_health_limits_are_upgraded_but_chosen_ones_kept() {
        let up = |t: &str| {
            let mut c = Config::parse(t).unwrap();
            let changed = upgrade_health_limits(t, &mut c);
            (changed, c.disk_health.critical_percent, c.disk_health.warn_percent)
        };
        assert_eq!(up("[disk_health]\ncritical_percent = 80.0\nwarn_percent = 90.0\n"), (true, 25.0, 50.0));
        assert_eq!(up("[disk_health]\ncritical_percent = 60.0\nwarn_percent = 90.0\n"), (false, 60.0, 90.0));
        assert_eq!(up("[disk_health]\ncritical_percent = 80.0\nwarn_percent = 90.0\nstrict = false\n"), (false, 80.0, 90.0));
        assert_eq!(up(""), (false, 25.0, 50.0));
    }

    #[test]
    fn every_setting_is_in_the_field_table_once() {
        let v = Config::default().as_value();
        let mut all = vec![];
        for (s, t) in v.as_table().unwrap() {
            all.extend(t.as_table().unwrap().keys().map(|k| format!("{s}.{k}")));
        }
        let mut listed: Vec<_> = FIELDS.iter().map(|f| f.path.to_string()).collect();
        all.sort();
        listed.sort();
        assert_eq!(all, listed);
        let mut flags: Vec<_> = FIELDS.iter().map(|f| f.flag).collect();
        flags.sort();
        flags.dedup();
        assert_eq!(flags.len(), FIELDS.len());
    }

    #[test]
    fn setting_text_validates_and_hides_secrets() {
        let mut v = Config::default().as_value();
        set_text(&mut v, field("disk_free.critical_gb").unwrap(), "100").unwrap();
        assert!(set_text(&mut v, field("cpu.warn_percent").unwrap(), "150").is_err());
        assert!(set_text(&mut v, field("cpu.enabled").unwrap(), "maybe").is_err());
        set_text(&mut v, field("kuma.url").unwrap(), "https://k.example/api/push/SeCrEt123?status=up&msg=OK&ping=").unwrap();
        assert!(!show(&v, field("kuma.url").unwrap()).contains("SeCrEt123"));
        let pw = field("ui.password").unwrap();
        assert!(!pw.ui && set_text(&mut v, pw, "short").is_err());
        set_text(&mut v, pw, "long enough").unwrap();
        assert_eq!(show(&v, pw), "set (hidden)");
        assert!(Config::parse("[ui]\npassword = \"typed by hand\"\n").is_err());
        let c = from_value(v).unwrap();
        assert_eq!(c.kuma.url, "https://k.example/api/push/SeCrEt123");
        assert_eq!(c.disk_free.critical_gb, 100.0);
    }

    #[test]
    fn example_file_is_complete_and_equals_defaults() {
        let text = include_str!("../../../examples/config.example.toml");
        assert!(unknown_keys(text).is_empty());
        assert_eq!(Config::parse(text).unwrap(), Config::default());
        let v: Value = text.parse().unwrap();
        for f in FIELDS {
            assert!(lookup(&v, f.path).is_some(), "{} missing from example", f.path);
        }
    }
}
