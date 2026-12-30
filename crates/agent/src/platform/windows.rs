//! Windows 7 and later. SBHA is a 32-bit program so that one file runs on every
//! store computer; registry access therefore asks for the 64-bit view.

use super::{Cpu, CpuTimes, Volume};
use crate::checks::{Battery, Defender, Guarding, Product, Protection};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::NetworkManagement::IpHelper::{GetBestRoute, SendARP, MIB_IPFORWARDROW};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::SystemInformation::*;
use windows_sys::Win32::System::Threading::GetSystemTimes;
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows_sys::Win32::UI::Shell::IsUserAnAdmin;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn from_wide(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|c| *c == 0).unwrap_or(w.len())])
}

pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

/// A program in the real System32, also when a 32-bit process would be
/// redirected to SysWOW64.
pub fn system32(exe: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
    let native = root.join("Sysnative").join(exe);
    if native.exists() { native } else { root.join("System32").join(exe) }
}

pub fn local_time(ts: i64) -> [u16; 6] {
    unsafe {
        let ticks = ((ts + 11_644_473_600).max(0) as u64) * 10_000_000;
        let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
        let (mut utc, mut loc): (SYSTEMTIME, SYSTEMTIME) = (std::mem::zeroed(), std::mem::zeroed());
        FileTimeToSystemTime(&ft, &mut utc);
        if SystemTimeToTzSpecificLocalTime(null(), &utc, &mut loc) == 0 {
            loc = utc;
        }
        [loc.wYear, loc.wMonth, loc.wDay, loc.wHour, loc.wMinute, loc.wSecond]
    }
}

pub fn host_name() -> String {
    std::env::var("COMPUTERNAME").ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "computer".into())
}

/// "Windows 11 Pro 24H2 (build 26100)"
pub fn os_name() -> String {
    let Some(k) = open_key(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion") else { return "Windows".into() };
    let text = os_text(&reg_text(k, "ProductName"), &reg_text(k, "DisplayVersion"), &reg_text(k, "CurrentBuildNumber"));
    unsafe { RegCloseKey(k) };
    text
}

/// Windows 11 still calls itself "Windows 10" in the registry.
fn os_text(product: &str, version: &str, build: &str) -> String {
    let n: u32 = build.parse().unwrap_or(0);
    let product = if n >= 22000 { product.replacen("Windows 10", "Windows 11", 1) } else { product.to_string() };
    let mut out = if product.is_empty() { "Windows".into() } else { product };
    if !version.is_empty() {
        out += &format!(" {version}");
    }
    if n > 0 {
        out += &format!(" (build {n})");
    }
    out
}

/// Physical processors with their names. They cannot change while Windows runs.
pub fn processors() -> Vec<Cpu> {
    static ONCE: std::sync::OnceLock<Vec<Cpu>> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        const SCRIPT: &str = "try { [Console]::OutputEncoding = [Text.Encoding]::UTF8 } catch {}; \
            Get-WmiObject Win32_Processor | ForEach-Object { 'cpu=' + $_.NumberOfCores + '|' + $_.NumberOfLogicalProcessors + '|' + $_.Name }";
        let mut cmd = Command::new(system32("WindowsPowerShell\\v1.0\\powershell.exe"));
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT]);
        parse_processors(&crate::util::run(&mut cmd, Duration::from_secs(40)).unwrap_or_default())
    })
    .clone()
}

pub fn parse_processors(text: &str) -> Vec<Cpu> {
    let one = |l: &str| {
        let mut f = l.trim().trim_start_matches('\u{feff}').strip_prefix("cpu=")?.splitn(3, '|');
        Some(Cpu { cores: f.next()?.parse().unwrap_or(0), threads: f.next()?.parse().unwrap_or(0), name: f.next()?.trim().into() })
    };
    text.lines().filter_map(one).collect()
}

/// The drive letters on a disk. smartctl calls PhysicalDrive0 /dev/sda, and so on.
pub fn drives_of(device: &str) -> Vec<String> {
    let Some([d @ b'a'..=b'z', rest @ ..]) = device.strip_prefix("/dev/sd").map(str::as_bytes) else { return vec![] };
    let disk = match rest {
        [] => (d - b'a') as u32,
        [e @ b'a'..=b'z'] => (d - b'a' + 1) as u32 * 26 + (e - b'a') as u32,
        _ => return vec![],
    };
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| (b'A' + i) as char).filter(|c| disk_number(*c) == Some(disk)).map(|c| format!("{c}:")).collect()
}

fn disk_number(letter: char) -> Option<u32> {
    use windows_sys::Win32::System::Ioctl::{IOCTL_STORAGE_GET_DEVICE_NUMBER, STORAGE_DEVICE_NUMBER};
    const DISK: u32 = 7; // FILE_DEVICE_DISK; a CD drive has numbers of its own
    unsafe {
        // Access 0 only asks for information and needs no administrator.
        let h = CreateFileW(wide(&format!("\\\\.\\{letter}:")).as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, 0);
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        let (mut n, mut got): (STORAGE_DEVICE_NUMBER, u32) = (std::mem::zeroed(), 0);
        let ok = windows_sys::Win32::System::IO::DeviceIoControl(h, IOCTL_STORAGE_GET_DEVICE_NUMBER, null(), 0, (&mut n as *mut STORAGE_DEVICE_NUMBER).cast(), std::mem::size_of::<STORAGE_DEVICE_NUMBER>() as u32, &mut got, null_mut());
        CloseHandle(h);
        (ok != 0 && n.DeviceType == DISK).then_some(n.DeviceNumber)
    }
}

pub fn uptime_seconds() -> i64 {
    unsafe { (GetTickCount64() / 1000) as i64 }
}

// -------------------------------------------------------- processor, memory

pub fn cpu_times() -> Option<CpuTimes> {
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut idle, mut kernel, mut user) = (zero, zero, zero);
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let n = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    let total = n(kernel) + n(user); // kernel time includes idle time
    Some(CpuTimes { busy: total.saturating_sub(n(idle)), total })
}

pub fn memory_percent() -> Option<f64> {
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut m) == 0 || m.ullTotalPhys == 0 {
            return None;
        }
        Some((m.ullTotalPhys - m.ullAvailPhys) as f64 / m.ullTotalPhys as f64 * 100.0)
    }
}

/// Real pagefile use. Windows' "commit charge" is a different number that looks
/// alarming on healthy computers. Negative: no pagefile.
pub fn swap_percent() -> Option<f64> {
    type Query = unsafe extern "system" fn(u32, *mut u8, u32, *mut u32) -> i32;
    const SYSTEM_PAGE_FILE_INFORMATION: u32 = 18;
    unsafe {
        let ntdll = GetModuleHandleW(wide("ntdll.dll").as_ptr());
        let f: Query = std::mem::transmute(GetProcAddress(ntdll, b"NtQuerySystemInformation\0".as_ptr())?);
        let mut buf = vec![0u64; 1024]; // u64 keeps the records aligned
        let bytes = buf.len() * 8;
        let mut used = 0u32;
        if f(SYSTEM_PAGE_FILE_INFORMATION, buf.as_mut_ptr().cast(), bytes as u32, &mut used) < 0 {
            return None;
        }
        let words = buf.as_ptr().cast::<u32>();
        let (mut at, mut total, mut in_use) = (0usize, 0u64, 0u64);
        // Record: NextEntryOffset, TotalSize, TotalInUse, PeakUsage, name.
        while used >= 16 && at + 16 <= (used as usize).min(bytes) {
            let w = |i: usize| *words.add(at / 4 + i);
            total += w(1) as u64;
            in_use += w(2) as u64;
            if w(0) == 0 {
                break;
            }
            at += w(0) as usize;
        }
        Some(if total == 0 { -1.0 } else { in_use as f64 / total as f64 * 100.0 })
    }
}

pub fn system_temperatures() -> Vec<(String, f64)> {
    vec![]
}

// ----------------------------------------------------------------- volumes

pub fn volumes() -> Vec<Volume> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).filter_map(|i| volume((b'A' + i) as char)).collect()
}

fn volume(letter: char) -> Option<Volume> {
    unsafe {
        let root = wide(&format!("{letter}:\\"));
        const FIXED: u32 = 3;
        if GetDriveTypeW(root.as_ptr()) != FIXED || !on_physical_disk(letter) {
            return None;
        }
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        if GetDiskFreeSpaceExW(root.as_ptr(), &mut avail, &mut total, &mut free) == 0 || total == 0 {
            return None; // locked (BitLocker) or unformatted
        }
        let mut flags = 0u32;
        let known = GetVolumeInformationW(root.as_ptr(), null_mut(), 0, null_mut(), null_mut(), &mut flags, null_mut(), 0) != 0;
        const READ_ONLY_VOLUME: u32 = 0x0008_0000;
        Some(Volume { name: format!("{letter}:"), total: total as f64, free: free as f64, read_only: known && flags & READ_ONLY_VOLUME != 0 })
    }
}

/// Cloud drives (Google Drive and similar) pretend to be fixed disks and even
/// answer disk queries. Only real ones are named \Device\HarddiskVolume3 or, for
/// dynamic disks, \Device\HarddiskDmVolumes\...
unsafe fn on_physical_disk(letter: char) -> bool {
    let mut buf = [0u16; 512];
    let n = QueryDosDeviceW(wide(&format!("{letter}:")).as_ptr(), buf.as_mut_ptr(), buf.len() as u32);
    n > 0 && is_disk_device(&from_wide(&buf))
}

fn is_disk_device(name: &str) -> bool {
    name.starts_with(r"\Device\Harddisk")
}

// ---------------------------------------------------------------- registry

fn open_key(path: &str) -> Option<HKEY> {
    let mut key: HKEY = 0;
    let r = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(path).as_ptr(), 0, KEY_READ | KEY_WOW64_64KEY, &mut key) };
    (r == ERROR_SUCCESS).then_some(key)
}

fn key_exists(path: &str) -> bool {
    open_key(path).map(|k| unsafe { RegCloseKey(k) }).is_some()
}

/// PendingFileRenameOperations is ignored: browsers and antivirus set it all the
/// time without needing a restart.
pub fn reboot_pending() -> Option<Vec<String>> {
    let base = r"SOFTWARE\Microsoft\Windows\CurrentVersion";
    if !key_exists(base) {
        return None;
    }
    let mut v = vec![];
    if key_exists(&format!(r"{base}\Component Based Servicing\RebootPending")) {
        v.push("Windows components".into());
    }
    if key_exists(&format!(r"{base}\WindowsUpdate\Auto Update\RebootRequired")) {
        v.push("Windows Update".into());
    }
    Some(v)
}

const APP_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\SBHA";

fn start_menu_link() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("ProgramData")?).join(r"Microsoft\Windows\Start Menu\Programs\SkylineBiz Health Agent.url"))
}

/// "Installed apps" (older: "Programs and Features") with an Uninstall button,
/// and the web page in the Start menu.
pub fn add_app_entry(ui: &crate::config::Ui) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("no program folder")?.to_path_buf();
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let t = local_time(crate::util::now());
    let size: u64 = [dir.clone(), dir.join("tools")].iter().flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten()).filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum();
    let texts = [
        ("DisplayName", "SkylineBiz Health Agent (SBHA)".to_string()),
        ("DisplayVersion", env!("CARGO_PKG_VERSION").into()),
        ("Publisher", "SkylineBiz Private Limited".into()),
        ("URLInfoAbout", "https://skylinebiz.in".into()),
        ("DisplayIcon", exe.display().to_string()),
        ("InstallLocation", dir.display().to_string()),
        ("InstallDate", format!("{:04}{:02}{:02}", t[0], t[1], t[2])),
        // cmd removes the outer pair of quotes.
        ("UninstallString", format!("\"{root}\\System32\\cmd.exe\" /c \"\"{}\"\"", dir.join("Uninstall-SBHA.bat").display())),
    ];
    let fail = |r: u32| format!("cannot add SBHA to the installed apps: {}", std::io::Error::from_raw_os_error(r as i32));
    unsafe {
        let mut key: HKEY = 0;
        let r = RegCreateKeyExW(HKEY_LOCAL_MACHINE, wide(APP_KEY).as_ptr(), 0, null(), 0, KEY_SET_VALUE | KEY_WOW64_64KEY, null(), &mut key, null_mut());
        if r != ERROR_SUCCESS {
            return Err(fail(r));
        }
        let mut worst = ERROR_SUCCESS;
        for (name, text) in &texts {
            let w = wide(text);
            worst = worst.max(RegSetValueExW(key, wide(name).as_ptr(), 0, REG_SZ, w.as_ptr().cast(), (w.len() * 2) as u32));
        }
        for (name, n) in [("NoModify", 1u32), ("NoRepair", 1), ("EstimatedSize", (size / 1024) as u32)] {
            worst = worst.max(RegSetValueExW(key, wide(name).as_ptr(), 0, REG_DWORD, n.to_le_bytes().as_ptr(), 4));
        }
        RegCloseKey(key);
        if worst != ERROR_SUCCESS {
            return Err(fail(worst));
        }
    }
    if let Some(link) = start_menu_link() {
        let _ = if ui.enabled {
            std::fs::write(link, format!("[InternetShortcut]\r\nURL={}\r\nIconFile={root}\\System32\\imageres.dll\r\nIconIndex=27\r\n", crate::ui::address(&ui.bind)))
        } else {
            std::fs::remove_file(link)
        };
    }
    println!("SBHA is listed in the installed apps of Windows.");
    Ok(())
}

pub fn app_entry_exists() -> bool {
    unsafe {
        let mut key: HKEY = 0;
        let ok = RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(APP_KEY).as_ptr(), 0, KEY_READ | KEY_WOW64_64KEY, &mut key) == ERROR_SUCCESS;
        if ok {
            RegCloseKey(key);
        }
        ok
    }
}

pub fn remove_app_entry() -> Result<(), String> {
    if let Some(link) = start_menu_link() {
        let _ = std::fs::remove_file(link);
    }
    match unsafe { RegDeleteKeyExW(HKEY_LOCAL_MACHINE, wide(APP_KEY).as_ptr(), KEY_WOW64_64KEY, 0) } {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        r => Err(format!("cannot remove SBHA from the installed apps: {}", std::io::Error::from_raw_os_error(r as i32))),
    }
}

const ENV_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

/// PATH with `dir` added or removed, or None when nothing changes.
pub fn edit_path(current: &str, dir: &str, add: bool) -> Option<String> {
    let clean = |s: &str| s.trim().trim_matches('"').trim_end_matches('\\').to_ascii_lowercase();
    let has = current.split(';').any(|p| clean(p) == clean(dir));
    match (add, has) {
        (true, false) if current.trim_end_matches(';').is_empty() => Some(dir.to_string()),
        (true, false) => Some(format!("{};{dir}", current.trim_end_matches(';'))),
        (false, true) => Some(current.split(';').filter(|p| clean(p) != clean(dir)).collect::<Vec<_>>().join(";")),
        _ => None,
    }
}

/// Add or remove a folder in the system PATH, keeping the value's type.
pub fn change_system_path(dir: &str, add: bool) -> Result<bool, String> {
    let fail = |what: &str, code: u32| format!("cannot {what} the system PATH: {}", std::io::Error::from_raw_os_error(code as i32));
    unsafe {
        let mut key: HKEY = 0;
        let r = RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(ENV_KEY).as_ptr(), 0, KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY, &mut key);
        if r != ERROR_SUCCESS {
            return Err(fail("open", r));
        }
        let result = (|| {
            let name = wide("Path");
            let (mut kind, mut size) = (0u32, 0u32);
            let r = RegQueryValueExW(key, name.as_ptr(), null(), &mut kind, null_mut(), &mut size);
            if r != ERROR_SUCCESS {
                return Err(fail("read", r));
            }
            let mut buf = vec![0u16; size as usize / 2 + 1];
            let r = RegQueryValueExW(key, name.as_ptr(), null(), &mut kind, buf.as_mut_ptr().cast(), &mut size);
            if r != ERROR_SUCCESS || (kind != REG_SZ && kind != REG_EXPAND_SZ) {
                return Err(fail("read", r));
            }
            let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
            let current = String::from_utf16(&buf[..len]).map_err(|_| "the system PATH contains invalid text; left unchanged".to_string())?;
            let Some(new) = edit_path(&current, dir, add) else { return Ok(false) };
            let w = wide(&new);
            let r = RegSetValueExW(key, name.as_ptr(), 0, kind, w.as_ptr().cast(), (w.len() * 2) as u32);
            if r != ERROR_SUCCESS { Err(fail("change", r)) } else { Ok(true) }
        })();
        RegCloseKey(key);
        if result == Ok(true) {
            use windows_sys::Win32::UI::WindowsAndMessaging::*;
            let mut out = 0usize;
            SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, wide("Environment").as_ptr() as isize, SMTO_ABORTIFHUNG, 3000, &mut out);
        }
        result
    }
}

// ------------------------------------------- power, processes, services

pub fn battery() -> Option<Battery> {
    unsafe {
        let mut s: SYSTEM_POWER_STATUS = std::mem::zeroed();
        if GetSystemPowerStatus(&mut s) == 0 || s.BatteryFlag & 128 != 0 || s.BatteryFlag == 255 {
            return None;
        }
        Some(Battery { on_battery: s.ACLineStatus == 0, percent: (s.BatteryLifePercent <= 100).then_some(s.BatteryLifePercent as f64) })
    }
}

pub fn processes() -> Option<Vec<String>> {
    unsafe {
        let h = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut v = vec![];
        let mut more = Process32FirstW(h, &mut e) != 0;
        while more {
            v.push(from_wide(&e.szExeFile));
            more = Process32NextW(h, &mut e) != 0;
        }
        CloseHandle(h);
        Some(v)
    }
}

pub fn service_running(name: &str) -> Result<bool, String> {
    use windows_service::service::{ServiceAccess, ServiceState};
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    const NOT_INSTALLED: i32 = 1060;
    let mgr = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT).map_err(|e| e.to_string())?;
    match mgr.open_service(name, ServiceAccess::QUERY_STATUS) {
        Ok(s) => Ok(s.query_status().map_err(|e| e.to_string())?.current_state == ServiceState::Running),
        Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(NOT_INSTALLED) => Ok(false),
        Err(windows_service::Error::Winapi(e)) => Err(format!("cannot query: {e}")),
        Err(e) => Err(e.to_string()),
    }
}

// --------------------------------------------------------------- antivirus

/// Asking Defender starts PowerShell, so the answer is reused for 30 minutes.
/// Every antivirus registers itself with the Windows Security Center, so no
/// product needs to be known here. Windows Server has no Security Center.
pub fn antivirus() -> Protection {
    static CACHE: Mutex<Option<(Instant, Protection)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, p)) = cache.as_ref() {
        if at.elapsed() < Duration::from_secs(1800) {
            return p.clone();
        }
    }
    // Get-WmiObject also exists in the PowerShell 2.0 that ships with Windows 7.
    const SCRIPT: &str = "$ErrorActionPreference = 'SilentlyContinue'; try { [Console]::OutputEncoding = [Text.Encoding]::UTF8 } catch {}; \
        $s = Get-WmiObject -Namespace root\\Microsoft\\Windows\\Defender -Class MSFT_MpComputerStatus; \
        if ($s) { 'realtime=' + $s.RealTimeProtectionEnabled; 'age=' + $s.AntivirusSignatureAge; 'mode=' + $s.AMRunningMode }; \
        try { $a = @(Get-WmiObject -Namespace root\\SecurityCenter2 -Class AntiVirusProduct -ErrorAction Stop); 'center=ok'; \
        foreach ($p in $a) { if ($p) { 'product=' + $p.productState + '|' + $p.timestamp + '|' + $p.pathToSignedReportingExe + '|' + $p.displayName } } } catch {}";
    let mut cmd = Command::new(system32("WindowsPowerShell\\v1.0\\powershell.exe"));
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT]);
    let text = crate::util::run(&mut cmd, Duration::from_secs(40)).unwrap_or_default();
    let products = parse_products(&text, program_missing);
    let drivers = if products.is_none() { antivirus_drivers() } else { None };
    let p = Protection { products, drivers, defender: parse_defender(&text) };
    // Look again soon after a bad answer: just after the start of Windows the
    // Security Center is not ready yet.
    let fine = p.products.iter().flatten().any(|x| x.state == Guarding::On && x.up_to_date) || p.defender.as_ref().is_some_and(|d| d.realtime == Some(true)) || p.drivers.iter().flatten().any(|d| d.1);
    *cache = fine.then(|| (Instant::now(), p.clone()));
    p
}

fn sub_keys(key: HKEY) -> Vec<String> {
    let mut out = vec![];
    let mut name = [0u16; 256];
    for i in 0.. {
        let mut n = name.len() as u32;
        match unsafe { RegEnumKeyExW(key, i, name.as_mut_ptr(), &mut n, null(), null_mut(), null_mut(), null_mut()) } {
            ERROR_SUCCESS => out.push(from_wide(&name)),
            ERROR_MORE_DATA => {}
            _ => break,
        }
    }
    out
}

fn reg_text(key: HKEY, name: &str) -> String {
    let mut buf = [0u16; 1024];
    let (mut kind, mut size) = (0u32, (buf.len() * 2 - 2) as u32);
    let r = unsafe { RegQueryValueExW(key, wide(name).as_ptr(), null(), &mut kind, buf.as_mut_ptr().cast(), &mut size) };
    if r == ERROR_SUCCESS && (kind == REG_SZ || kind == REG_EXPAND_SZ) { from_wide(&buf) } else { String::new() }
}

/// Microsoft assigns the "altitudes" 320000 to 329999 to antivirus drivers only.
fn antivirus_altitude(text: &str) -> bool {
    text.trim().parse::<f64>().is_ok_and(|a| (320_000.0..330_000.0).contains(&a))
}

/// Defender is asked directly, and Microsoft's other drivers in that range are
/// interfaces. MpFilter is its antivirus for servers before 2016.
fn counts_as_antivirus(driver: &str, company: &str) -> bool {
    driver.eq_ignore_ascii_case("MpFilter") || !(company.starts_with("Microsoft") || ["WdFilter", "wesp"].iter().any(|n| driver.eq_ignore_ascii_case(n)))
}

/// Antivirus products by their file-scanning driver, and whether it runs.
/// None: nothing found, but some places could not be read.
fn antivirus_drivers() -> Option<Vec<(String, bool)>> {
    const SERVICES: &str = r"SYSTEM\CurrentControlSet\Services";
    let all = open_key(SERVICES)?;
    let names = sub_keys(all);
    unsafe { RegCloseKey(all) };
    let mut out: Vec<(String, bool)> = vec![];
    let mut hidden = false;
    for id in names {
        let path = format!("{SERVICES}\\{id}");
        let mut hit = false;
        for sub in ["Instances", "Parameters\\Instances"] {
            let mut key: HKEY = 0;
            let place = format!("{path}\\{sub}");
            match unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(&place).as_ptr(), 0, KEY_READ | KEY_WOW64_64KEY, &mut key) } {
                ERROR_SUCCESS => {}
                ERROR_ACCESS_DENIED => {
                    hidden = true;
                    continue;
                }
                _ => continue,
            }
            for instance in sub_keys(key) {
                if let Some(k) = open_key(&format!("{place}\\{instance}")) {
                    hit |= antivirus_altitude(&reg_text(k, "Altitude"));
                    unsafe { RegCloseKey(k) };
                }
            }
            unsafe { RegCloseKey(key) };
        }
        let Some(key) = hit.then(|| open_key(&path)).flatten() else { continue };
        let (image, label) = (reg_text(key, "ImagePath"), reg_text(key, "DisplayName"));
        unsafe { RegCloseKey(key) };
        let company = company_of(&driver_file(&image)).unwrap_or_default();
        if !counts_as_antivirus(&id, &company) {
            continue;
        }
        let name = [company, label, id.clone()].into_iter().map(|s| s.trim().to_string()).find(|s| !s.is_empty() && !s.starts_with('@')).unwrap_or_default();
        let running = service_running(&id).unwrap_or(false);
        match out.iter_mut().find(|o| o.0 == name) {
            Some(o) => o.1 |= running, // several drivers of one product
            None => out.push((name, running)),
        }
    }
    (!out.is_empty() || !hidden).then_some(out)
}

/// Drivers are registered as "\SystemRoot\System32\x", "System32\x" or "\??\C:\x".
fn driver_file(image: &str) -> PathBuf {
    let p = image.trim().trim_matches('"').trim_start_matches(r"\??\");
    let starts = |s: &str| p.get(..s.len()).is_some_and(|h| h.eq_ignore_ascii_case(s));
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
    let inside = if starts(r"\SystemRoot\") {
        &p[12..]
    } else if starts(r"system32\") {
        p
    } else if root.to_str().is_some_and(|r| starts(&format!("{r}\\"))) {
        &p[root.as_os_str().len() + 1..]
    } else {
        return p.into();
    };
    match inside.get(..9) {
        Some(h) if h.eq_ignore_ascii_case(r"system32\") => system32(&inside[9..]),
        _ => root.join(inside),
    }
}

/// The company name in the version details of a program file.
fn company_of(file: &Path) -> Option<String> {
    let name = wide(&file.display().to_string());
    unsafe {
        let mut unused = 0u32;
        let size = GetFileVersionInfoSizeW(name.as_ptr(), &mut unused);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(name.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let query = |what: &str| {
            let (mut p, mut n) = (null_mut::<core::ffi::c_void>(), 0u32);
            (VerQueryValueW(data.as_ptr().cast(), wide(what).as_ptr(), &mut p, &mut n) != 0 && n > 0 && !p.is_null()).then_some((p, n))
        };
        let (p, n) = query("\\VarFileInfo\\Translation")?;
        if n < 4 {
            return None;
        }
        let lang = std::slice::from_raw_parts(p.cast::<u16>(), 2);
        let (p, n) = query(&format!("\\StringFileInfo\\{:04x}{:04x}\\CompanyName", lang[0], lang[1]))?;
        Some(from_wide(std::slice::from_raw_parts(p.cast::<u16>(), n as usize)).trim().to_string()).filter(|s| !s.is_empty())
    }
}

/// True only when Windows is sure that the program does not exist.
fn program_missing(path: &str) -> bool {
    let mut p = path.trim().trim_matches('"').to_string();
    // SBHA is a 32-bit program, for which %ProgramFiles% is the (x86) folder.
    for (name, vars) in [("%ProgramFiles%", ["ProgramW6432", "ProgramFiles"]), ("%SystemRoot%", ["SystemRoot", "windir"]), ("%ProgramData%", ["ProgramData", "ALLUSERSPROFILE"])] {
        if p.get(..name.len()).is_some_and(|s| s.eq_ignore_ascii_case(name)) {
            let Some(v) = vars.iter().find_map(std::env::var_os) else { return false };
            p.replace_range(..name.len(), &v.to_string_lossy());
        }
    }
    let lower = p.to_ascii_lowercase();
    if let Some(i) = lower.find("\\system32\\") {
        p = system32(&p[i + 10..]).display().to_string();
    }
    let plain = p.as_bytes().get(1..3) == Some(b":\\");
    plain && std::fs::metadata(&p).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// None: the Security Center did not answer. Updates of an antivirus often
/// leave the entry of the old version behind, and that still says "on".
pub fn parse_products(text: &str, missing: impl Fn(&str) -> bool) -> Option<Vec<Product>> {
    text.lines().find(|l| l.trim() == "center=ok")?;
    let mut found: Vec<(Option<std::time::SystemTime>, Product)> = vec![];
    for l in text.lines() {
        let mut f = l.trim().strip_prefix("product=").unwrap_or("").splitn(4, '|');
        let (Some(Ok(state)), Some(at), Some(exe), Some(name)) = (f.next().map(str::parse::<u32>), f.next(), f.next(), f.next()) else { continue };
        let name = name.trim().to_string();
        // Defender moves its program without telling; Windows itself keeps this entry right.
        if missing(exe) && !name.contains("Defender") {
            continue;
        }
        let p = Product {
            name,
            state: match state & 0xF000 {
                0x1000 => Guarding::On,
                0x2000 => Guarding::Paused,
                0x3000 => Guarding::Expired,
                _ => Guarding::Off,
            },
            up_to_date: state & 0xF0 == 0,
        };
        let at = httpdate::parse_http_date(at).ok();
        match found.iter_mut().find(|o| o.1.name == p.name) {
            Some(o) if at > o.0 => *o = (at, p),
            Some(_) => {}
            None => found.push((at, p)),
        }
    }
    Some(found.into_iter().map(|x| x.1).collect())
}

pub fn parse_defender(text: &str) -> Option<Defender> {
    let text = text.trim_start_matches('\u{feff}');
    let get = |k: &str| text.lines().find_map(|l| l.trim().strip_prefix(k)).map(str::trim);
    let realtime = match get("realtime=")?.to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    };
    // Defender reports 65535 or more when it has never had definitions.
    Some(Defender { realtime, signature_age_days: get("age=").and_then(|a| a.parse().ok()), mode: get("mode=").unwrap_or("").into() })
}

// ----------------------------------------------------------------- network

/// The default gateway and whether it answers. ARP is used instead of ping
/// because many routers ignore ping.
pub fn gateway() -> Option<(String, bool)> {
    unsafe {
        let mut row: MIB_IPFORWARDROW = std::mem::zeroed();
        let outside = u32::from_ne_bytes([8, 8, 8, 8]);
        if GetBestRoute(outside, 0, &mut row) != NO_ERROR || row.dwForwardNextHop == 0 {
            return None;
        }
        let ip = std::net::Ipv4Addr::from(row.dwForwardNextHop.to_ne_bytes());
        let mut mac = [0u32; 2];
        let mut len = 6u32;
        let ok = SendARP(row.dwForwardNextHop, 0, mac.as_mut_ptr().cast(), &mut len) == NO_ERROR;
        Some((ip.to_string(), ok))
    }
}

// ------------------------------------------------------------- permissions

fn icacls(path: &Path, args: &[&str]) -> bool {
    let mut c = Command::new(system32("icacls.exe"));
    c.arg(path).args(args);
    crate::util::run(&mut c, Duration::from_secs(20)).is_ok()
}

/// The configuration holds the Kuma token and names the program the service
/// runs, so ordinary users may neither read nor change it.
/// (S-1-5-18 is SYSTEM, S-1-5-32-544 Administrators, S-1-5-32-545 Users.)
pub fn restrict_to_admins(path: &Path) {
    if is_admin() {
        icacls(path, &["/setowner", "*S-1-5-32-544"]);
        icacls(path, &["/inheritance:r", "/grant:r", "*S-1-5-18:F", "*S-1-5-32-544:F"]);
    }
}

/// Whether a file belongs to Administrators or SYSTEM. Every Windows user may
/// create folders in ProgramData, so a file there proves nothing by itself.
pub fn owned_by_admins(path: &Path) -> bool {
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{IsWellKnownSid, WinBuiltinAdministratorsSid, WinLocalSystemSid, OWNER_SECURITY_INFORMATION};
    unsafe {
        let (mut owner, mut sd) = (null_mut(), null_mut());
        let r = GetNamedSecurityInfoW(wide(&path.display().to_string()).as_ptr(), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, &mut owner, null_mut(), null_mut(), null_mut(), &mut sd);
        if r != ERROR_SUCCESS {
            return false;
        }
        let yes = IsWellKnownSid(owner, WinBuiltinAdministratorsSid) != 0 || IsWellKnownSid(owner, WinLocalSystemSid) != 0;
        LocalFree(sd);
        yes
    }
}

/// Data folder: administrators write, everyone else may read (status, log).
pub fn secure_data_dir(dir: &Path) {
    if is_admin() {
        icacls(dir, &["/setowner", "*S-1-5-32-544"]);
        icacls(dir, &["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", "*S-1-5-32-545:(OI)(CI)RX"]);
    }
}

/// Start SBHA again with administrator rights in its own window (UAC prompt).
pub fn run_elevated(args: &str) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let Ok(exe) = std::env::current_exe() else { return false };
    let r = unsafe { ShellExecuteW(0, wide("runas").as_ptr(), wide(&exe.display().to_string()).as_ptr(), wide(args).as_ptr(), null(), 1) };
    r > 32
}

/// Show typed characters in the console, or hide them (passwords).
pub fn echo(on: bool) {
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_ECHO_INPUT, STD_INPUT_HANDLE};
    unsafe {
        let (h, mut mode) = (GetStdHandle(STD_INPUT_HANDLE), 0);
        if GetConsoleMode(h, &mut mode) != 0 {
            SetConsoleMode(h, if on { mode | ENABLE_ECHO_INPUT } else { mode & !ENABLE_ECHO_INPUT });
        }
    }
}

pub fn open_browser(url: &str) {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
    let _ = Command::new(root.join("explorer.exe")).arg(url).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_11_is_named_correctly() {
        assert_eq!(os_text("Windows 10 Pro", "24H2", "26100"), "Windows 11 Pro 24H2 (build 26100)");
        assert_eq!(os_text("Windows Server 2022 Standard", "21H2", "20348"), "Windows Server 2022 Standard 21H2 (build 20348)");
        assert_eq!(os_text("", "", ""), "Windows");
        assert!(os_name().starts_with("Windows") && !host_name().is_empty());
    }

    #[test]
    fn path_editing_is_exact_and_reversible() {
        let p = r"C:\Windows;%SystemRoot%\x;C:\Program Files\SBHA-old";
        let d = r"C:\Program Files\SBHA";
        let added = edit_path(p, d, true).unwrap();
        assert_eq!(added, format!("{p};{d}"));
        assert_eq!(edit_path(&added, r"c:\program files\sbha\", true), None);
        assert_eq!(edit_path(&added, d, false).unwrap(), p);
        assert_eq!(edit_path(p, d, false), None);
    }

    #[test]
    fn processor_names_and_drive_letters() {
        let p = parse_processors("cpu=6|12|AMD Ryzen 5 5500U  with Radeon Graphics \r\ncpu=||Old CPU\r\nnoise\r\n");
        assert_eq!(p.iter().map(|c| c.text()).collect::<Vec<_>>(), ["AMD Ryzen 5 5500U with Radeon Graphics, 6 cores, 12 threads", "Old CPU"]);
        let system = std::env::var("SystemDrive").unwrap();
        assert!((b'a'..=b'z').any(|c| drives_of(&format!("/dev/sd{}", c as char)).contains(&system)));
        assert!(drives_of("/dev/csmi0,0").is_empty() && drives_of("").is_empty());
    }

    #[test]
    fn antivirus_drivers_on_servers() {
        assert!(antivirus_altitude("320400.17907724441") && antivirus_altitude("328010"));
        assert!(!antivirus_altitude("330000") && !antivirus_altitude("180451") && !antivirus_altitude(""));
        assert!(counts_as_antivirus("abc", "Any Company") && counts_as_antivirus("abc", "") && counts_as_antivirus("MpFilter", "Microsoft Corporation"));
        assert!(!counts_as_antivirus("wesp", "") && !counts_as_antivirus("new", "Microsoft Corporation"));
        for p in [r"\SystemRoot\System32\drivers\ntfs.sys", r"system32\DRIVERS\ntfs.sys", r"\??\C:\Windows\System32\drivers\ntfs.sys"] {
            assert_eq!(company_of(&driver_file(p)).as_deref(), Some("Microsoft Corporation"), "{p}");
        }
        // The real question must work on every Windows; what it finds differs.
        println!("antivirus drivers here: {:?}", antivirus_drivers());
    }

    #[test]
    fn security_center_entries() {
        let text = "realtime=False\r\nmode=Not running\r\ncenter=ok\r\n\
            product=262144|Thu, 15 May 2025 12:28:29 GMT|C:\\old\\av.exe|Any Security\r\n\
            product=266240|Tue, 29 Dec 2026 15:55:51 GMT|C:\\new\\av.exe|Any Security\r\n\
            product=262144|Mon, 25 May 2026 07:45:17 GMT|C:\\mid\\av.exe|Any Security\r\n\
            product=266240|Mon, 25 May 2026 07:45:17 GMT|C:\\gone\\x.exe|Removed Antivirus\r\n\
            product=393472|Tue, 17 Nov 2026 10:16:07 GMT|%ProgramFiles%\\gone\\MsMpeng.exe|Windows Defender\r\n\
            product=266256|x|C:\\y.exe|Old | Definitions\r\nproduct=broken\r\n";
        let p = parse_products(text, |e| e.contains("gone")).unwrap();
        let v: Vec<_> = p.iter().map(|x| (x.name.as_str(), x.state, x.up_to_date)).collect();
        assert_eq!(v, [("Any Security", Guarding::On, true), ("Windows Defender", Guarding::Off, true), ("Old | Definitions", Guarding::On, false)]);
        assert_eq!(parse_products("realtime=True\n", |_| false), None);
        assert_eq!(parse_products("center=ok\n", |_| false), Some(vec![]));
        assert!(program_missing("C:\\no\\such.exe") && program_missing("%ProgramFiles%\\no\\such.exe") && !program_missing("windowsdefender://"));
        assert!(!program_missing("%SystemRoot%\\system32\\cmd.exe") && !program_missing(""));
    }

    #[test]
    fn file_ownership() {
        assert!(owned_by_admins(Path::new("C:\\ProgramData")));
        assert!(!owned_by_admins(Path::new("C:\\no\\such\\file")));
        if !is_admin() {
            let p = std::env::temp_dir().join(format!("sbha-own-{}", std::process::id()));
            std::fs::write(&p, "x").unwrap();
            assert!(!owned_by_admins(&p));
            std::fs::remove_file(p).unwrap();
        }
    }

    #[test]
    fn cloud_drives_are_not_disks() {
        assert!(is_disk_device(r"\Device\HarddiskVolume3") && is_disk_device(r"\Device\HarddiskDmVolumes\X\Volume1"));
        assert!(!is_disk_device(r"\Device\Volume{042dcf0d-1a8b-3c45-87b7-1a3469d2a54b}"));
        assert!(!is_disk_device(r"\Device\WebDavRedirector\;Z:0\host\share"));
    }

    #[test]
    fn defender_output() {
        let d = parse_defender("realtime=True\r\nage=3\r\nmode=Normal\r\n").unwrap();
        assert_eq!(d, Defender { realtime: Some(true), signature_age_days: Some(3.0), mode: "Normal".into() });
        assert!(parse_defender("").is_none());
    }

    #[test]
    fn live_readings_are_plausible() {
        let a = cpu_times().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let cpu = super::super::cpu_between(a, cpu_times().unwrap()).unwrap();
        assert!((0.0..=100.0).contains(&cpu));
        assert!((1.0..=100.0).contains(&memory_percent().unwrap()));
        assert!(swap_percent().is_some_and(|s| s <= 100.0));
        assert!(volumes().iter().any(|v| v.name == "C:" && v.total > v.free && !v.read_only));
        assert!(processes().unwrap().len() > 5);
        assert!(uptime_seconds() > 0);
        assert_eq!(service_running("no-such-service-sbha"), Ok(false));
        assert!(reboot_pending().is_some());
    }
}
