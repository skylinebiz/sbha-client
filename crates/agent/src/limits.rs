//! Own limits for single components: one disk, one drive, one backup, ...
//! A component is named by the id of its check, for example "disk:<serial>",
//! "space:D:" or "backup:E:\Daily". What is not set here follows the shared
//! settings.

use crate::checks::{Check, Status, G_DISK};
use crate::config::Config;
use crate::engine::Snapshot;
use crate::util::num;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limit {
    pub item: String,
    /// Only for people: what the item is called.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ignore: bool,
    /// A failure is shown as a warning and never reported as "down".
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub only_warn: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warn: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alert: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warn_gb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alert_gb: Option<f64>,
}

pub const KEYS: [&str; 8] = ["item", "name", "ignore", "only_warn", "warn", "alert", "warn_gb", "alert_gb"];

/// What kind of numbers a component has.
struct Shape {
    unit: &'static str,
    max: f64,
    /// Low values are bad (health, free space) or high ones (temperature, age).
    low_is_bad: bool,
    gb: bool,
}

/// Outer None: components of this kind do not exist. Inner None: no numbers.
fn shape(item: &str) -> Option<Option<Shape>> {
    let s = |unit, max, low_is_bad, gb| Some(Some(Shape { unit, max, low_is_bad, gb }));
    let (kind, rest) = item.split_once(':')?;
    if rest.is_empty() {
        return None;
    }
    match kind {
        "disk" => s("%", 100.0, true, false),
        "space" => s("%", 100.0, true, true),
        "disk_temp" | "temperature" => s("C", 150.0, false, false),
        "backup" => s("hours", 1e9, false, false),
        "writable" | "process" | "service" | "port" | "http" => Some(None),
        _ => None,
    }
}

impl Config {
    pub fn limit(&self, item: &str) -> Option<&Limit> {
        self.limits.iter().find(|l| l.item.eq_ignore_ascii_case(item))
    }

    /// Warning and alert level for a component.
    pub fn levels(&self, item: &str, warn: f64, alert: f64) -> (f64, f64) {
        let l = self.limit(item);
        (l.and_then(|l| l.warn).unwrap_or(warn), l.and_then(|l| l.alert).unwrap_or(alert))
    }

    fn shared(&self, item: &str) -> (f64, f64) {
        match item.split(':').next().unwrap_or("") {
            "disk" => (self.disk_health.warn_percent, self.disk_health.critical_percent),
            "disk_temp" => (self.disk_health.temperature_warn_c, self.disk_health.temperature_critical_c),
            "temperature" => (self.system_temperature.warn_c, self.system_temperature.critical_c),
            "backup" => (self.backup.warn_hours, self.backup.critical_hours),
            _ => (self.disk_free.warn_percent, self.disk_free.critical_percent),
        }
    }

    pub fn validate_limits(&self) -> Result<(), String> {
        for (i, l) in self.limits.iter().enumerate() {
            let who = if l.name.is_empty() { &l.item } else { &l.name };
            let shape = shape(&l.item).ok_or(format!("limits: {:?} is not a component. Type \"sbha limits\" to see them", l.item))?;
            if self.limits[..i].iter().any(|o| o.item.eq_ignore_ascii_case(&l.item)) {
                return Err(format!("limits: {who} is listed twice"));
            }
            let numbers = [("warn", l.warn), ("alert", l.alert), ("warn_gb", l.warn_gb), ("alert_gb", l.alert_gb)];
            for (key, v) in numbers.iter().filter_map(|(k, v)| v.map(|v| (*k, v))) {
                let max = match &shape {
                    Some(s) if !key.ends_with("_gb") => s.max,
                    Some(s) if s.gb => 1e9,
                    _ => return Err(format!("{who} - there is no {key} level for this component")),
                };
                if !(v >= 0.0 && v <= max) {
                    return Err(format!("{who} - {key} must be between 0 and {max} (it is {v})"));
                }
            }
            let Some(s) = shape else { continue };
            // As with the shared settings, free space is only compared when
            // both levels were chosen here.
            if s.gb && (l.warn.is_none() || l.alert.is_none()) {
                continue;
            }
            let (warn, alert) = self.shared(&l.item);
            let (warn, alert) = self.levels(&l.item, warn, alert);
            if if s.low_is_bad { alert > warn } else { alert < warn } {
                let word = if s.low_is_bad { "above" } else { "below" };
                return Err(format!("{who} - the alert level ({}) must not be {word} the warning level ({})", num(alert), num(warn)));
            }
        }
        Ok(())
    }

    /// Change one value from text. Empty text returns to the shared setting.
    pub fn set_limit(&mut self, item: &str, key: &str, text: &str, name: &str) -> Result<(), String> {
        let text = text.trim();
        shape(item).ok_or(format!("{item:?} is not a component. Type \"sbha limits\" to see them"))?;
        if item.len() > 400 || self.limits.len() >= 500 {
            return Err("too many or too long limits".into());
        }
        let yes = || match text.to_ascii_lowercase().as_str() {
            "yes" | "y" | "true" | "on" | "1" => Ok(true),
            "no" | "n" | "false" | "off" | "0" | "" => Ok(false),
            _ => Err(format!("{key}: expected yes or no, got {text:?}")),
        };
        let number = || match text {
            "" => Ok(None),
            t => t.trim_end_matches('%').trim().parse::<f64>().ok().filter(|n| n.is_finite()).map(Some).ok_or(format!("{key}: expected a number, got {text:?}")),
        };
        let at = self.limits.iter().position(|l| l.item.eq_ignore_ascii_case(item)).unwrap_or_else(|| {
            self.limits.push(Limit { item: item.into(), ..Limit::default() });
            self.limits.len() - 1
        });
        let l = &mut self.limits[at];
        if !name.is_empty() {
            l.name = name.into();
        }
        match key {
            "check" => l.ignore = !(text.is_empty() || yes()?),
            "only_warn" => l.only_warn = yes()?,
            "warn" => l.warn = number()?,
            "alert" => l.alert = number()?,
            "warn_gb" => l.warn_gb = number()?,
            "alert_gb" => l.alert_gb = number()?,
            _ => return Err(format!("unknown value {key:?}; possible: warn, alert, warn_gb, alert_gb, check, only_warn")),
        }
        self.limits.retain(|l| *l != Limit { item: l.item.clone(), name: l.name.clone(), ..Limit::default() });
        Ok(())
    }

    /// Leave out what is switched off, and soften what may only warn.
    pub fn apply_limits(&self, checks: &mut Vec<Check>) {
        if self.limits.is_empty() {
            return;
        }
        checks.retain(|c| !self.limit(&c.id).is_some_and(|l| l.ignore));
        for c in checks {
            let Some(l) = self.limit(&c.id) else { continue };
            if l.only_warn && c.status == Status::Critical {
                c.status = Status::Warn;
            }
            c.threshold += if l.only_warn { " (own limits, only warns)" } else { " (own limits)" };
        }
    }
}

/// One line in the lists of the web page and `sbha limits`.
#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    pub id: String,
    /// The thing itself; its checks are shown together.
    pub title: String,
    pub label: String,
    pub present: bool,
}

/// Everything seen at the last check, then what only has own limits (switched
/// off, or not connected now).
pub fn components(cfg: &Config, snap: Option<&Snapshot>) -> Vec<Component> {
    let mut out: Vec<Component> = vec![];
    for c in snap.iter().flat_map(|s| &s.results.checks) {
        if shape(&c.id).is_none() {
            continue;
        }
        let rest = c.id.split_once(':').map_or("", |x| x.1);
        let disk = snap.iter().flat_map(|s| &s.results.disks).find(|d| c.group == G_DISK && d.key() == rest);
        let title = match disk {
            Some(d) => format!("{} ({})", d.title(), d.details()),
            None if c.id.starts_with("space:") || c.id.starts_with("writable:") => format!("Drive {rest}"),
            None => c.label.clone(),
        };
        out.push(Component { id: c.id.clone(), title, label: word(&c.id).into(), present: true });
    }
    for l in &cfg.limits {
        if !out.iter().any(|c| c.id.eq_ignore_ascii_case(&l.item)) {
            let title = if l.name.is_empty() { l.item.clone() } else { l.name.clone() };
            // Next to the other checks of the same disk or drive.
            let at = out.iter().rposition(|c| c.title == title).map_or(out.len(), |i| i + 1);
            out.insert(at, Component { id: l.item.clone(), title, label: word(&l.item).into(), present: false });
        }
    }
    out
}

fn word(id: &str) -> &'static str {
    match id.split(':').next().unwrap_or("") {
        "disk" => "Health",
        "disk_temp" | "temperature" => "Temperature",
        "space" => "Free space",
        "writable" => "Read-only check",
        "backup" => "Age of the newest backup",
        _ => "Must be available",
    }
}

/// Key, label, unit, own value, shared value, largest value.
type Number = (&'static str, &'static str, &'static str, Option<f64>, f64, f64);

/// (key, label, unit, own value, shared value, highest value)
pub fn numbers(cfg: &Config, id: &str) -> Vec<Number> {
    let Some(Some(s)) = shape(id) else { return vec![] };
    let l = cfg.limit(id).cloned().unwrap_or_default();
    let (warn, alert) = cfg.shared(id);
    let (w, a) = if s.low_is_bad { ("Warn below", "Alert below") } else { ("Warn at", "Alert at") };
    let mut v = vec![("warn", w, s.unit, l.warn, warn, s.max), ("alert", a, s.unit, l.alert, alert, s.max)];
    if s.gb {
        v.insert(1, ("warn_gb", w, "GB", l.warn_gb, cfg.disk_free.warn_gb, 1e9));
        v.push(("alert_gb", a, "GB", l.alert_gb, cfg.disk_free.critical_gb, 1e9));
    }
    v
}

pub fn describe(cfg: &Config, snap: Option<&Snapshot>) -> Vec<Value> {
    let one = |c: Component| {
        let l = cfg.limit(&c.id).cloned().unwrap_or_default();
        let n: Vec<Value> = numbers(cfg, &c.id)
            .into_iter()
            .map(|(key, label, unit, own, shared, max)| json!({"key": key, "label": label, "unit": unit, "value": own.map(num).unwrap_or_default(), "shared": num(shared), "max": max}))
            .collect();
        json!({"id": c.id, "title": c.title, "label": c.label, "present": c.present, "check": !l.ignore, "only_warn": l.only_warn, "numbers": n})
    };
    components(cfg, snap).into_iter().map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_levels_replace_shared_ones_only_for_that_component() {
        let mut c = Config::default();
        c.set_limit("disk:A1", "alert", "10", "Disk0").unwrap();
        c.set_limit("space:D:", "warn_gb", "5", "").unwrap();
        c.validate().unwrap();
        assert_eq!(c.levels("disk:a1", 50.0, 25.0), (50.0, 10.0));
        assert_eq!(c.levels("disk:B2", 50.0, 25.0), (50.0, 25.0));
        let text = c.to_toml();
        assert_eq!(Config::parse(&text).unwrap(), c);
        assert!(crate::config::unknown_keys(&text).is_empty(), "{text}");
        assert_eq!(crate::config::unknown_keys("[[limits]]\nitem = \"disk:A\"\nwarm = 3\n"), ["limits.warm"]);
        // Back to the shared settings leaves nothing behind.
        c.set_limit("disk:A1", "alert", "", "").unwrap();
        c.set_limit("space:d:", "warn_gb", "", "").unwrap();
        assert_eq!(c, Config::default());
    }

    #[test]
    fn impossible_limits_are_refused() {
        let bad = |item: &str, key: &str, v: &str| {
            let mut c = Config::default();
            c.set_limit(item, key, v, "").and_then(|_| c.validate()).is_err()
        };
        assert!(bad("disk:A", "alert", "60")); // above the shared warning level of 50
        assert!(bad("disk_temp:A", "warn", "70")); // above the shared alert level of 60
        assert!(bad("disk:A", "warn", "101") && bad("disk:A", "warn", "x") && bad("disk:A", "warn_gb", "5"));
        assert!(bad("service:X", "warn", "5") && bad("cpu", "warn", "5") && bad("nothing:X", "warn", "5") && bad("disk:", "warn", "5"));
        assert!(!bad("disk_temp:A", "alert", "80") && !bad("backup:D:\\b", "alert", "200") && !bad("space:D:", "alert", "20"));
        assert!(Config::parse("[[limits]]\nitem = \"disk:A\"\nwarn = 40\n[[limits]]\nitem = \"disk:a\"\nwarn = 30\n").is_err());
    }

    #[test]
    fn switched_off_and_only_warning() {
        let mut c = Config::default();
        c.set_limit("service:A", "check", "no", "Service A").unwrap();
        c.set_limit("service:B", "only_warn", "yes", "").unwrap();
        let row = |id: &str| Check { id: id.into(), group: "g".into(), label: id.into(), status: Status::Critical, value: String::new(), threshold: String::new() };
        let mut rows = vec![row("service:A"), row("service:B"), row("service:C")];
        c.apply_limits(&mut rows);
        assert_eq!(rows.iter().map(|r| (r.id.as_str(), r.status)).collect::<Vec<_>>(), [("service:B", Status::Warn), ("service:C", Status::Critical)]);
        // What is switched off stays in the list, or nobody could switch it on.
        let s = Snapshot { results: crate::checks::Results { checks: rows, ..Default::default() }, ..Default::default() };
        let list = components(&c, Some(&s));
        assert!(list.iter().any(|x| x.id == "service:A" && !x.present && x.title == "Service A") && list.len() == 3);
    }
}
