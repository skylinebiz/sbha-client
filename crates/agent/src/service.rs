//! Background service: Windows service or systemd unit.

use crate::cli::Args;
use crate::config::Config;
use crate::engine::{Engine, Paths, STOP};
use crate::platform;
use crate::util::log_to;
use std::sync::atomic::Ordering;

pub const NAME: &str = "SBHA";
/// How the service manager of this system knows it.
const ID: &str = if cfg!(windows) { NAME } else if cfg!(target_os = "macos") { "in.skylinebiz.sbha" } else { "sbha" };
pub const DISPLAY: &str = "SkylineBiz Health Agent";

fn monitor(paths: &Paths, echo: bool) {
    if let Some(dir) = paths.config.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    log_to(paths.log(), echo);
    let ui = {
        let p = paths.clone();
        std::thread::spawn(move || crate::ui::serve_configured(&p))
    };
    // Should a bug ever panic, the process ends and the service manager restarts it.
    Engine::new(paths.clone(), true).run();
    let _ = ui.join();
}

pub fn run(args: &Args, paths: &Paths) -> Result<(), String> {
    #[cfg(windows)]
    if args.service {
        return win::dispatch(paths);
    }
    if !paths.config.exists() {
        return Err(format!("{} does not exist. Run \"sbha configure\" first.", paths.config.display()));
    }
    stop_on_signal();
    monitor(paths, !args.service);
    Ok(())
}

#[cfg(unix)]
fn stop_on_signal() {
    extern "C" fn stop(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }
    unsafe {
        libc::signal(libc::SIGTERM, stop as extern "C" fn(libc::c_int) as libc::sighandler_t);
        libc::signal(libc::SIGINT, stop as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }
}

#[cfg(windows)]
fn stop_on_signal() {
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    unsafe extern "system" fn stop(_: u32) -> i32 {
        STOP.store(true, Ordering::Relaxed);
        1
    }
    unsafe {
        SetConsoleCtrlHandler(Some(stop), 1);
    }
}

pub fn describe() -> String {
    match platform::service_running(ID) {
        Ok(true) => "running".into(),
        Ok(false) => "NOT RUNNING".into(),
        Err(_) => "unknown".into(),
    }
}

fn need_admin() -> Result<(), String> {
    platform::is_admin().then_some(()).ok_or_else(|| if cfg!(windows) { "this needs administrator rights. Open the command prompt with \"Run as administrator\"." } else { "this needs root rights (sudo)." }.into())
}

fn steps(title: &str, list: &[String]) {
    println!("{title} (dry run, nothing is changed):");
    for (i, s) in list.iter().enumerate() {
        println!("  {}. {s}", i + 1);
    }
}

/// The service runs with full rights. If an ordinary user wrote the file, that
/// person must not decide which program it starts or who can reach its web page.
fn distrust(cfg: &mut Config, trusted: bool) -> bool {
    let clean = Config { ui: Default::default(), ..cfg.clone() };
    let clean = Config { disk_health: crate::config::DiskHealth { smartctl_path: String::new(), ..clean.disk_health.clone() }, ..clean };
    let changed = !trusted && *cfg != clean;
    if changed {
        *cfg = clean;
    }
    changed
}

/// The configuration after the changes a new version needs, and whether it
/// differs from the file.
pub fn load_checked(paths: &Paths, trusted: bool) -> Result<(Config, bool), String> {
    let mut cfg = Config::load(&paths.config)?;
    let text = std::fs::read_to_string(&paths.config).unwrap_or_default();
    let limits = crate::config::upgrade_health_limits(&text, &mut cfg);
    if limits {
        println!("Note: disk health is now calculated like Hard Disk Sentinel. The old limits (80/90%) were changed to its defaults (alert <25%, warn <50%).");
    }
    let reset = distrust(&mut cfg, trusted);
    if reset {
        println!("Note: config.toml was not created by an administrator. Its smartctl and web page settings were reset.");
    }
    Ok((cfg, limits || reset))
}

/// The service must start with a valid configuration and a protected folder.
fn prepare(paths: &Paths) -> Result<(), String> {
    let dir = paths.config.parent().ok_or("invalid configuration path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    platform::secure_data_dir(dir);
    if paths.config.exists() {
        let trusted = platform::owned_by_admins(&paths.config);
        platform::restrict_to_admins(&paths.config);
        let (cfg, changed) = load_checked(paths, trusted)?;
        if changed {
            cfg.save(&paths.config)?;
        }
        Ok(())
    } else {
        Config::default().save(&paths.config)
    }
}

#[cfg(windows)]
pub use win::{install, uninstall};

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::OsString;
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};
    use windows_service::service::*;
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    use windows_service::{define_windows_service, service_dispatcher};

    static PATHS: OnceLock<Paths> = OnceLock::new();
    define_windows_service!(entry, service_main);

    pub fn dispatch(paths: &Paths) -> Result<(), String> {
        let _ = PATHS.set(paths.clone());
        service_dispatcher::start(NAME, entry).map_err(|_| "--service is only for the Windows service manager; use \"sbha run\"".into())
    }

    fn service_main(_: Vec<OsString>) {
        let paths = PATHS.get().expect("set before dispatch").clone();
        let Ok(handle) = service_control_handler::register(NAME, |c| match c {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                STOP.store(true, Ordering::Relaxed);
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        }) else {
            return;
        };
        let report = |state, accept, hint| {
            let _ = handle.set_service_status(ServiceStatus {
                service_type: ServiceType::OWN_PROCESS,
                current_state: state,
                controls_accepted: accept,
                exit_code: ServiceExitCode::Win32(0),
                checkpoint: 0,
                wait_hint: Duration::from_secs(hint),
                process_id: None,
            });
        };
        report(ServiceState::Running, ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN, 0);
        let p = paths.clone();
        let worker = std::thread::spawn(move || monitor(&p, false));
        while !STOP.load(Ordering::Relaxed) && !worker.is_finished() {
            std::thread::sleep(Duration::from_millis(200));
        }
        report(ServiceState::StopPending, ServiceControlAccept::empty(), 15);
        crate::engine::mark_clean_stop(&paths);
        let end = Instant::now() + Duration::from_secs(10);
        while !worker.is_finished() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        if !worker.is_finished() {
            crate::util::log("stopped in the middle of a check");
        }
        report(ServiceState::Stopped, ServiceControlAccept::empty(), 0);
    }

    fn text(e: windows_service::Error) -> String {
        match e {
            windows_service::Error::Winapi(e) => e.to_string(),
            e => e.to_string(),
        }
    }

    fn stop(s: &Service) -> Result<(), String> {
        let _ = s.stop();
        for _ in 0..150 {
            if s.query_status().map_err(text)?.current_state == ServiceState::Stopped {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Err("the service did not stop within 30 seconds; restart the computer and try again".into())
    }

    pub fn install(args: &Args, paths: &Paths) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut launch: Vec<OsString> = vec!["run".into(), "--service".into()];
        if let Some(c) = &args.config {
            launch.push("--config".into());
            launch.push(std::env::current_dir().map(|d| d.join(c)).unwrap_or_else(|_| c.clone()).into());
        }
        if args.dry_run {
            steps("Install service", &[
                format!("Protect the data folder {} (administrators only for config.toml)", paths.config.parent().unwrap_or(&paths.config).display()),
                format!("Create the service {NAME} (display name \"{DISPLAY}\"), start type: automatic, account: LocalSystem"),
                format!("Program: \"{}\" {}", exe.display(), launch.iter().map(|s| s.to_string_lossy()).collect::<Vec<_>>().join(" ")),
                "On failure: restart after 60 seconds".into(),
                "Start the service".into(),
            ]);
            return Ok(());
        }
        need_admin()?;
        prepare(paths)?;
        let mgr = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE).map_err(text)?;
        let info = ServiceInfo {
            name: NAME.into(),
            display_name: DISPLAY.into(),
            service_type: ServiceType::OWN_PROCESS,
            start_type: ServiceStartType::AutoStart,
            error_control: ServiceErrorControl::Normal,
            executable_path: exe,
            launch_arguments: launch,
            dependencies: vec![],
            account_name: None,
            account_password: None,
        };
        let access = ServiceAccess::QUERY_STATUS | ServiceAccess::START | ServiceAccess::STOP | ServiceAccess::CHANGE_CONFIG;
        let s = match mgr.open_service(NAME, access) {
            Ok(s) => {
                stop(&s)?;
                s.change_config(&info).map_err(text)?;
                s
            }
            Err(_) => mgr.create_service(&info, access).map_err(text)?,
        };
        s.set_description("Watches hard disk health and the whole computer, and reports to the central server or Uptime Kuma.").map_err(text)?;
        let again = ServiceAction { action_type: ServiceActionType::Restart, delay: Duration::from_secs(60) };
        s.update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(86400)),
            reboot_msg: None,
            command: None,
            actions: Some(vec![again.clone(), again.clone(), again]),
        })
        .map_err(text)?;
        s.start::<&str>(&[]).map_err(text)?;
        println!("Service \"{DISPLAY}\" is installed and started.");
        Ok(())
    }

    pub fn uninstall(args: &Args) -> Result<(), String> {
        if args.dry_run {
            steps("Remove service", &[format!("Stop the service {NAME}"), format!("Delete the service {NAME}")]);
            return Ok(());
        }
        need_admin()?;
        let mgr = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT).map_err(text)?;
        match mgr.open_service(NAME, ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE) {
            Ok(s) => {
                stop(&s)?;
                s.delete().map_err(text)?;
                println!("Service \"{DISPLAY}\" is removed.");
            }
            Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(1060) => println!("The service is not installed."),
            Err(e) => return Err(text(e)),
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
pub use mac::{install, uninstall};

#[cfg(any(target_os = "macos", test))]
fn plist(exe: &str, config: &str) -> String {
    let x = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let args: String = [exe, "run", "--service", "--config", config].iter().map(|a| format!("    <string>{}</string>\n", x(a))).collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>in.skylinebiz.sbha</string>\n  <key>ProgramArguments</key>\n  <array>\n{args}  </array>\n  <key>RunAtLoad</key>\n  <true/>\n  <key>KeepAlive</key>\n  <true/>\n  <key>ThrottleInterval</key>\n  <integer>60</integer>\n</dict>\n</plist>\n"
    )
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::process::Command;
    const FILE: &str = "/Library/LaunchDaemons/in.skylinebiz.sbha.plist";

    fn launchctl(args: &[&str]) -> Result<(), String> {
        let out = Command::new("/bin/launchctl").args(args).output().map_err(|e| format!("launchctl: {e}"))?;
        out.status.success().then_some(()).ok_or(format!("launchctl {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
    }

    pub fn install(args: &Args, paths: &Paths) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let config = std::fs::canonicalize(&paths.config).unwrap_or(paths.config.clone());
        let text = plist(&exe.display().to_string(), &config.display().to_string());
        if args.dry_run {
            steps("Install service", &[format!("Write {FILE}:\n\n{text}"), format!("launchctl bootstrap system {FILE}")]);
            return Ok(());
        }
        need_admin()?;
        prepare(paths)?;
        let _ = launchctl(&["bootout", &format!("system/{ID}")]);
        std::fs::write(FILE, text).map_err(|e| format!("cannot write {FILE}: {e}"))?;
        // The old copy may still be on its way out.
        for wait in 0..20 {
            match launchctl(&["bootstrap", "system", FILE]) {
                Ok(()) => break,
                Err(e) if wait == 19 => return Err(e),
                Err(_) => std::thread::sleep(std::time::Duration::from_secs(1)),
            }
        }
        println!("Service \"{DISPLAY}\" is installed and started.");
        Ok(())
    }

    pub fn uninstall(args: &Args) -> Result<(), String> {
        if args.dry_run {
            steps("Remove service", &[format!("launchctl bootout system/{ID}"), format!("Delete {FILE}")]);
            return Ok(());
        }
        need_admin()?;
        let _ = launchctl(&["bootout", &format!("system/{ID}")]);
        let _ = std::fs::remove_file(FILE);
        println!("Service \"{DISPLAY}\" is removed.");
        Ok(())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
const UNIT: &str = "/etc/systemd/system/sbha.service";

#[cfg(all(unix, not(target_os = "macos")))]
fn systemctl(args: &[&str]) -> Result<(), String> {
    let ok = std::process::Command::new("systemctl").args(args).status().map_err(|e| format!("systemctl: {e}"))?.success();
    ok.then_some(()).ok_or(format!("systemctl {} failed", args.join(" ")))
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn install(args: &Args, paths: &Paths) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let config = std::fs::canonicalize(&paths.config).unwrap_or(paths.config.clone());
    let unit = format!(
        "[Unit]\nDescription={DISPLAY}\nAfter=network.target\n\n[Service]\nExecStart=\"{}\" run --service --config \"{}\"\nRestart=always\nRestartSec=60\n\n[Install]\nWantedBy=multi-user.target\n",
        exe.display(),
        config.display()
    );
    if args.dry_run {
        steps("Install service", &[format!("Write {UNIT}:\n\n{unit}"), "systemctl daemon-reload".into(), "systemctl enable sbha".into(), "systemctl restart sbha".into()]);
        return Ok(());
    }
    need_admin()?;
    prepare(paths)?;
    std::fs::write(UNIT, unit).map_err(|e| format!("cannot write {UNIT}: {e}"))?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "sbha"])?;
    systemctl(&["restart", "sbha"])?;
    println!("Service \"{DISPLAY}\" is installed and started.");
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn uninstall(args: &Args) -> Result<(), String> {
    if args.dry_run {
        steps("Remove service", &["systemctl disable --now sbha".into(), format!("Delete {UNIT}"), "systemctl daemon-reload".into()]);
        return Ok(());
    }
    need_admin()?;
    let _ = systemctl(&["disable", "--now", "sbha"]);
    let _ = std::fs::remove_file(UNIT);
    systemctl(&["daemon-reload"])?;
    println!("Service \"{DISPLAY}\" is removed.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_service_file_escapes_paths() {
        let p = plist("/usr/local/sbha/sbha", "/Library/A & B/config.toml");
        assert!(p.contains("<string>/Library/A &amp; B/config.toml</string>") && p.contains("<string>--service</string>"));
    }

    #[test]
    fn a_planted_config_cannot_choose_the_program_the_service_runs() {
        let mut c = Config::default();
        c.disk_health.smartctl_path = r"C:\Users\x\evil.exe".into();
        c.agent.name = "Store".into();
        let mut kept = c.clone();
        assert!(!distrust(&mut kept, true) && kept == c);
        assert!(distrust(&mut c, false));
        assert!(c.disk_health.smartctl_path.is_empty() && c.agent.name == "Store");
    }
}
