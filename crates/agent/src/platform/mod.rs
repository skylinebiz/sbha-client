//! Everything that differs between Windows, Linux and macOS.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use self::unix::*;

#[cfg(all(unix, not(target_os = "macos")))]
mod linux;
#[cfg(all(unix, not(target_os = "macos")))]
pub use self::linux::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use self::macos::*;
/// Reads the answers of Apple's tools; tested on every system.
#[cfg(any(target_os = "macos", test))]
mod macos_text;

#[derive(Debug, Clone, PartialEq)]
pub struct Volume {
    pub name: String,
    pub total: f64,
    pub free: f64,
    pub read_only: bool,
}

/// Gigabytes are decimal (10^9), the way disks are sold.
impl Volume {
    pub fn total_gb(&self) -> f64 {
        self.total / 1e9
    }
    pub fn free_gb(&self) -> f64 {
        self.free / 1e9
    }
    pub fn free_percent(&self) -> f64 {
        if self.total > 0.0 { self.free / self.total * 100.0 } else { 0.0 }
    }
}

/// One physical processor (not one core).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Cpu {
    pub name: String,
    pub cores: u32,
    pub threads: u32,
}

impl Cpu {
    pub fn text(&self) -> String {
        let name = self.name.split_whitespace().collect::<Vec<_>>().join(" ");
        let name = if name.is_empty() { "unknown processor".into() } else { name };
        if self.cores == 0 { name } else { format!("{name}, {} cores, {} threads", self.cores, self.threads) }
    }
}

/// Busy and total processor time since boot, in arbitrary units.
#[derive(Debug, Clone, Copy)]
pub struct CpuTimes {
    pub busy: u64,
    pub total: u64,
}

pub fn cpu_between(a: CpuTimes, b: CpuTimes) -> Option<f64> {
    let total = b.total.checked_sub(a.total).filter(|t| *t > 0)?;
    Some((b.busy.saturating_sub(a.busy) as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
}
