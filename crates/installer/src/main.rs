//! sbha-setup.exe: one double-click installs or upgrades everything.

include!(concat!(env!("OUT_DIR"), "/payload.rs"));

/// Every file an installation needs. Checked before anything is touched.
const REQUIRED: &[&str] = &[
    "sbha.exe",
    "tools/x64/smartctl.exe",
    "tools/x86/smartctl.exe",
    "tools/drivedb.h",
    "tools/COPYING.txt",
    "tools/AUTHORS.txt",
    "Install-SBHA.bat",
    "Uninstall-SBHA.bat",
    "README.md",
    "INSTALL.md",
    "RELEASE_NOTES.md",
    "THIRD_PARTY_NOTICES.md",
    "LICENSE",
    "config.example.toml",
];

const HELP: &str = "SkylineBiz Health Agent (SBHA) installer

Double-click to install or upgrade. Options:
  --configure            Ask for the settings again during an upgrade
  --install-dir <folder> Install somewhere else (default C:\\Program Files\\SBHA)
  --dry-run              Only show what would be done
  --list                 List the files inside this installer
  --extract-only <dir>   Unpack the files, install nothing
  --no-pause             Do not wait for Enter at the end
  --help, --version";

#[derive(Debug, Default, PartialEq)]
struct Options {
    configure: bool,
    dry_run: bool,
    list: bool,
    no_pause: bool,
    help: bool,
    version: bool,
    install_dir: Option<String>,
    extract: Option<String>,
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut dir = || it.next().filter(|d| !d.is_empty()).cloned().ok_or(format!("{a} needs a folder"));
        match a.as_str() {
            "--configure" => o.configure = true,
            "--dry-run" => o.dry_run = true,
            "--list" => o.list = true,
            "--no-pause" => o.no_pause = true,
            "--help" | "-h" => o.help = true,
            "--version" => o.version = true,
            "--install-dir" => o.install_dir = Some(dir()?),
            "--extract-only" => o.extract = Some(dir()?),
            _ => return Err(format!("unknown option {a}\n\n{HELP}")),
        }
    }
    Ok(o)
}

fn missing(names: &[&str]) -> Vec<&'static str> {
    REQUIRED.iter().filter(|r| !names.contains(r)).copied().collect()
}

/// Where a payload file goes on this kind of computer; None: not needed here.
fn target(name: &str, x64: bool) -> Option<String> {
    let (mine, other) = if x64 { ("tools/x64/", "tools/x86/") } else { ("tools/x86/", "tools/x64/") };
    if name.starts_with(other) {
        return None;
    }
    Some(match name.strip_prefix(mine) {
        Some(n) => format!("tools/{n}"),
        None => name.to_string(),
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = parse(&args);
    let pause = !options.as_ref().is_ok_and(|o| o.no_pause || o.list || o.help || o.version || o.extract.is_some());
    let code = match options.and_then(|o| run(&o, &args)) {
        Ok(Outcome::Done) => 0,
        Ok(Outcome::Elevated(code)) => std::process::exit(code),
        Err(e) => {
            eprintln!("\n----------------------------------------------------------------\nSBHA WAS NOT INSTALLED COMPLETELY\n\n{e}\n\nPlease take a photo or screenshot of this window and send it to\nyour SkylineBiz contact.\n----------------------------------------------------------------");
            1
        }
    };
    if pause && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        println!("\nPress Enter to close.");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    std::process::exit(code);
}

enum Outcome {
    Done,
    /// The work was done by a copy with administrator rights.
    Elevated(i32),
}

fn run(o: &Options, args: &[String]) -> Result<Outcome, String> {
    if o.help {
        println!("{HELP}");
        return Ok(Outcome::Done);
    }
    if o.version {
        println!("sbha-setup {}", env!("CARGO_PKG_VERSION"));
        return Ok(Outcome::Done);
    }
    let names: Vec<&str> = FILES.iter().map(|f| f.0).collect();
    let gaps = missing(&names);
    if !gaps.is_empty() {
        return Err(format!("This installer is incomplete (missing: {}). Please download it again.", gaps.join(", ")));
    }
    if o.list {
        for (n, d) in FILES {
            println!("{:>9}  {n}", d.len());
        }
        return Ok(Outcome::Done);
    }
    if let Some(dir) = &o.extract {
        for (n, d) in FILES {
            put(std::path::Path::new(dir), n, d)?;
        }
        println!("{} files unpacked to {dir}", FILES.len());
        return Ok(Outcome::Done);
    }
    #[cfg(windows)]
    return win::install(o, args);
    #[cfg(not(windows))]
    {
        let _ = (args, target("", true));
        Err("This installer is for Windows.".into())
    }
}

/// Write one file and read it back, so a bad disk or an interfering antivirus
/// is noticed now and not at the first check.
fn put(dir: &std::path::Path, name: &str, data: &[u8]) -> Result<(), String> {
    let path = name.split('/').fold(dir.to_path_buf(), |p, part| p.join(part));
    let fail = |e: std::io::Error| format!("Cannot write {}: {e}", path.display());
    std::fs::create_dir_all(path.parent().expect("inside dir")).map_err(fail)?;
    let mut tries = 0;
    while let Err(e) = std::fs::write(&path, data) {
        tries += 1;
        if tries > 20 {
            return Err(fail(e)); // still locked by the stopping service or a scanner
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    if std::fs::read(&path).map_err(fail)? != data {
        return Err(format!("{} was changed while it was written. An antivirus program may be interfering.", path.display()));
    }
    Ok(())
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant, SystemTime};
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::SystemInformation::{GetNativeSystemInfo, SYSTEM_INFO};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};

    fn is_x64() -> bool {
        unsafe {
            let mut s: SYSTEM_INFO = std::mem::zeroed();
            GetNativeSystemInfo(&mut s);
            s.Anonymous.Anonymous.wProcessorArchitecture == 9 // AMD64
        }
    }

    fn env_dir(names: &[&str], default: &str) -> PathBuf {
        names.iter().find_map(std::env::var_os).map(PathBuf::from).unwrap_or_else(|| default.into())
    }

    fn elevate(args: &[String]) -> Result<Outcome, String> {
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let quoted: Vec<String> = args.iter().map(|a| format!("\"{}\"", a.trim_end_matches('\\'))).collect();
        let (verb, file, par) = (wide("runas"), wide(&exe.display().to_string()), wide(&quoted.join(" ")));
        unsafe {
            let mut i: SHELLEXECUTEINFOW = std::mem::zeroed();
            i.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            i.fMask = SEE_MASK_NOCLOSEPROCESS;
            i.lpVerb = verb.as_ptr();
            i.lpFile = file.as_ptr();
            i.lpParameters = par.as_ptr();
            i.nShow = 1;
            if ShellExecuteExW(&mut i) == 0 || i.hProcess == 0 {
                return Err("Administrator permission is needed. Start the installer again and choose \"Yes\" when Windows asks.".into());
            }
            WaitForSingleObject(i.hProcess, INFINITE);
            let mut code = 1u32;
            GetExitCodeProcess(i.hProcess, &mut code);
            CloseHandle(i.hProcess);
            Ok(Outcome::Elevated(code as i32))
        }
    }

    fn sbha(exe: &Path, args: &[&str], what: &str) -> Result<(), String> {
        let s = Command::new(exe).args(args).status().map_err(|e| format!("Cannot start {}: {e}", exe.display()))?;
        if s.success() { Ok(()) } else { Err(format!("{what} did not succeed (see the message above).")) }
    }

    pub fn install(o: &Options, args: &[String]) -> Result<Outcome, String> {
        let x64 = is_x64();
        let dir = o.install_dir.as_ref().map(PathBuf::from).unwrap_or_else(|| env_dir(&["ProgramW6432", "ProgramFiles"], "C:\\Program Files").join("SBHA"));
        if !dir.is_absolute() || dir.parent().is_none() {
            return Err("--install-dir must be a complete folder path such as D:\\SBHA".into());
        }
        let data = env_dir(&["ProgramData"], "C:\\ProgramData").join("SBHA");
        let config = data.join("config.toml");
        let files: Vec<(String, &[u8])> = FILES.iter().filter_map(|(n, d)| target(n, x64).map(|t| (t, *d))).collect();

        if o.dry_run {
            let upgrade = config.exists();
            println!("SBHA {} - dry run, nothing is changed\n", env!("CARGO_PKG_VERSION"));
            println!("1. Stop the SBHA service if it is running");
            println!("2. Write {} files to {} ({} smartctl):", files.len(), dir.display(), if x64 { "64-bit" } else { "32-bit" });
            files.iter().for_each(|(n, _)| println!("     {}", n.replace('/', "\\")));
            println!("3. Add {} to the system PATH", dir.display());
            println!("4. {}", if upgrade && !o.configure { format!("Keep the existing settings in {}", config.display()) } else { format!("Ask for the settings and save them in {}", config.display()) });
            println!("5. Ask for the web page port ({})", if upgrade { "only if another program uses the present one" } else { "9717 is suggested when it is free" });
            println!("6. Ask for a web page password, unless there is one already");
            println!("7. Install and start the service \"SkylineBiz Health Agent\" (starts with Windows)");
            println!("8. Add SBHA to the installed apps of Windows, for uninstalling, and to the Start menu");
            println!("9. Show \"sbha status\"");
            return Ok(Outcome::Done);
        }
        if unsafe { IsUserAnAdmin() } == 0 {
            println!("Asking Windows for administrator permission...");
            return elevate(args);
        }

        let upgrade = config.exists();
        println!("SkylineBiz Health Agent (SBHA) {} - {}\n", env!("CARGO_PKG_VERSION"), if upgrade { "upgrade" } else { "installation" });
        let system = env_dir(&["SystemRoot"], "C:\\Windows").join("System32");
        let _ = Command::new(system.join("net.exe")).args(["stop", "SBHA"]).output(); // fails when not installed
        println!("Copying files to {} ...", dir.display());
        for (n, d) in &files {
            put(&dir, n, d)?;
        }
        let exe = dir.join("sbha.exe");
        sbha(&exe, &["system-path", "add", &dir.display().to_string()], "Adding SBHA to the system PATH")?;
        if upgrade && !o.configure {
            println!("Existing settings are kept: {}", config.display());
        } else {
            sbha(&exe, &["configure"], "Configuration")?;
        }
        sbha(&exe, if upgrade && !o.configure { &["web-port", "--if-missing"] } else { &["web-port"] }, "Choosing the web page port")?;
        sbha(&exe, &["set-password", "--if-missing"], "Setting the web page password")?;
        let begin = SystemTime::now();
        sbha(&exe, &["install-service"], "Starting the background service")?;
        sbha(&exe, &["app-entry", "add"], "Adding SBHA to the installed apps")?;
        println!("Waiting for the first check...");
        let first = data.join("status.json");
        let end = Instant::now() + Duration::from_secs(90);
        while Instant::now() < end && !std::fs::metadata(&first).and_then(|m| m.modified()).is_ok_and(|t| t > begin) {
            std::thread::sleep(Duration::from_millis(500));
        }
        // Exit codes 1 and 2 describe the computer's health, not the installation.
        let shown = Command::new(&exe).arg("status").status().map_err(|e| format!("Cannot start {}: {e}", exe.display()))?;
        if shown.code().map_or(true, |c| c > 2) {
            return Err("SBHA was installed but its status could not be shown.".into());
        }
        println!("SBHA is installed. Any new command prompt can run: sbha status");
        Ok(Outcome::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_is_complete() {
        if option_env!("SBHA_PAYLOAD").is_none() {
            return; // plain "cargo test": nothing embedded
        }
        let names: Vec<&str> = FILES.iter().map(|f| f.0).collect();
        assert!(missing(&names).is_empty(), "missing {:?}", missing(&names));
        assert_eq!(names.len(), REQUIRED.len(), "unexpected files: {names:?}");
        assert!(FILES.iter().all(|f| !f.1.is_empty()));
    }

    #[test]
    fn incomplete_payload_is_noticed() {
        assert_eq!(missing(&REQUIRED[1..]), ["sbha.exe"]);
    }

    #[test]
    fn one_matching_smartctl_is_installed_as_tools_smartctl() {
        for x64 in [true, false] {
            let t: Vec<String> = REQUIRED.iter().filter_map(|n| target(n, x64)).collect();
            assert_eq!(t.iter().filter(|n| *n == "tools/smartctl.exe").count(), 1);
            assert!(!t.iter().any(|n| n.contains("x64") || n.contains("x86")));
        }
    }

    #[test]
    fn options() {
        let p = |s: &str| parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>());
        assert_eq!(p("--install-dir D:\\S --no-pause").unwrap(), Options { install_dir: Some("D:\\S".into()), no_pause: true, ..Default::default() });
        assert!(p("--install-dir").is_err() && p("--what").is_err());
    }
}
