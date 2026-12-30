//! What Linux and macOS have in common.

use std::fs;
use std::path::Path;

pub fn is_admin() -> bool {
    unsafe { libc::geteuid() == 0 }
}

pub fn local_time(ts: i64) -> [u16; 6] {
    unsafe {
        #[allow(deprecated)] // only a note about musl's future type width
        let t = ts as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        [(tm.tm_year + 1900) as u16, (tm.tm_mon + 1) as u16, tm.tm_mday as u16, tm.tm_hour as u16, tm.tm_min as u16, tm.tm_sec as u16]
    }
}

fn mode(path: &Path, bits: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(bits));
}

pub fn restrict_to_admins(path: &Path) {
    mode(path, 0o600);
}

pub fn owned_by_admins(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).is_ok_and(|m| m.uid() == 0)
}

pub fn secure_data_dir(dir: &Path) {
    mode(dir, 0o755);
}

pub fn run_elevated(_args: &str) -> bool {
    false
}

pub fn echo(on: bool) {
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(0, &mut t) == 0 {
            t.c_lflag = if on { t.c_lflag | libc::ECHO } else { t.c_lflag & !libc::ECHO };
            libc::tcsetattr(0, libc::TCSANOW, &t);
        }
    }
}

/// Only macOS has one way that always works.
pub fn open_browser(_url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(_url).status();
}


pub fn host_name() -> String {
    let mut buf = [0u8; 256];
    unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) };
    let name = String::from_utf8_lossy(&buf[..buf.iter().position(|b| *b == 0).unwrap_or(0)]).into_owned();
    let name = name.trim_end_matches(".local").to_string();
    if name.is_empty() { "computer".into() } else { name }
}
