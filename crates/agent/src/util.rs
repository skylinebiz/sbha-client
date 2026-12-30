//! Small helpers: time, formatting, atomic writes, child processes, logging.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn fmt_time(ts: i64) -> String {
    let t = crate::platform::local_time(ts);
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t[0], t[1], t[2], t[3], t[4], t[5])
}

/// 96.0 -> "96", 96.45 -> "96.5"
pub fn num(x: f64) -> String {
    if (x - x.round()).abs() < 0.05 { format!("{x:.0}") } else { format!("{x:.1}") }
}

pub fn duration(secs: i64) -> String {
    let s = secs.max(0);
    match s {
        0..=119 => format!("{s}s"),
        120..=7199 => format!("{}m", s / 60),
        7200..=172_799 => format!("{}h {}m", s / 3600, s % 3600 / 60),
        _ => format!("{}d {}h", s / 86400, s % 86400 / 3600),
    }
}

pub fn parse_hhmm(t: &str) -> Option<u32> {
    let (h, m) = t.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Handles windows that pass midnight (22:00-06:00). Equal ends mean all day.
pub fn in_window(minute: u32, start: u32, end: u32) -> bool {
    match start.cmp(&end) {
        std::cmp::Ordering::Equal => true,
        std::cmp::Ordering::Less => minute >= start && minute < end,
        std::cmp::Ordering::Greater => minute >= start || minute < end,
    }
}

pub fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max.saturating_sub(3)).collect::<String>() + "..." }
}

/// Write to a temporary file in the same folder, then rename over the target,
/// so a power cut never leaves a half-written file.
pub fn write_atomic(path: &Path, data: &[u8], private: bool) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".new");
    let tmp = PathBuf::from(tmp);
    let err = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
    let _ = std::fs::remove_file(&tmp);
    let mut opt = std::fs::OpenOptions::new();
    opt.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opt.mode(if private { 0o600 } else { 0o644 });
    }
    let mut f = opt.open(&tmp).map_err(err)?;
    if private {
        crate::platform::restrict_to_admins(&tmp);
    }
    f.write_all(data).and_then(|_| f.sync_all()).map_err(err)?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        err(e)
    })
}

/// Run a program without a window and return its standard output. The exit code
/// is ignored on purpose: smartctl uses it as a set of status flags.
pub fn run(cmd: &mut Command, timeout: Duration) -> Result<String, String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start {name}: {e}"))?;
    let mut pipe = child.stdout.take().expect("stdout is piped");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = vec![];
        let _ = pipe.read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let end = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{name} did not finish within {}s", timeout.as_secs()));
            }
        }
    }
    let buf = rx.recv_timeout(Duration::from_secs(5)).map_err(|_| format!("{name}: output could not be read"))?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

// --------------------------------------------------------------------- log

const LOG_LIMIT: u64 = 2 * 1024 * 1024;
const LOG_KEEP: u32 = 3;

static LOG: Mutex<Option<(PathBuf, bool)>> = Mutex::new(None);

pub fn log_to(path: PathBuf, echo: bool) {
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some((path, echo));
}

/// Every line passes through the token mask, whatever the caller did.
pub fn log(text: &str) {
    let guard = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let Some((path, echo)) = guard.as_ref() else { return };
    let line = format!("{} {}", fmt_time(now()), crate::kuma::mask(text).replace(['\r', '\n'], " "));
    if *echo {
        println!("{line}");
    }
    if std::fs::metadata(path).map(|m| m.len() > LOG_LIMIT).unwrap_or(false) {
        rotate(path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

fn rotate(path: &Path) {
    let name = |n: u32| PathBuf::from(format!("{}.{n}", path.display()));
    for n in (1..LOG_KEEP).rev() {
        let _ = std::fs::rename(name(n), name(n + 1));
    }
    let _ = std::fs::rename(path, name(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_of_time() {
        let t = |s| parse_hhmm(s).unwrap();
        assert!(in_window(t("12:00"), t("09:00"), t("21:00")));
        assert!(!in_window(t("21:00"), t("09:00"), t("21:00")));
        assert!(in_window(t("02:00"), t("22:00"), t("06:00")));
        assert!(!in_window(t("12:00"), t("22:00"), t("06:00")));
        assert!(parse_hhmm("24:00").is_none() && parse_hhmm("9").is_none());
    }

    #[test]
    fn formatting() {
        assert_eq!((num(96.0), num(96.46)), ("96".into(), "96.5".into()));
        assert_eq!(duration(7500), "2h 5m");
        assert_eq!(cut("abcdefgh", 6), "abc...");
    }

    #[test]
    fn log_rotates_and_masks() {
        let dir = std::env::temp_dir().join(format!("sbha-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.log");
        std::fs::write(&p, vec![b'x'; LOG_LIMIT as usize + 1]).unwrap();
        log_to(p.clone(), false);
        log("push https://k/api/push/ToKeN99?status=up failed");
        *LOG.lock().unwrap() = None;
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(!text.contains("ToKeN99") && text.contains("failed"));
        assert!(dir.join("t.log.1").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
