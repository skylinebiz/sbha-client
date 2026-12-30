//! Command line: parsing, menu and the `status` report.

use crate::checks::{self, Status};
use crate::config::{self, Config, Kind, FIELDS, GROUPS};
use crate::engine::{Engine, Paths, Snapshot};
use crate::platform;
use crate::util::{duration, num};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;

#[derive(Debug, Default, PartialEq)]
pub struct Args {
    pub command: String,
    pub config: Option<PathBuf>,
    pub json: bool,
    pub dry_run: bool,
    pub non_interactive: bool,
    pub service: bool,
    pub pause: bool,
    pub if_missing: bool,
    pub settings: Vec<(&'static str, String)>,
    pub rest: Vec<String>,
}

pub fn parse(argv: Vec<String>) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = argv.into_iter();
    while let Some(arg) = it.next() {
        let Some(flag) = arg.strip_prefix("--") else {
            match arg.as_str() {
                "-h" => a.command = "help".into(),
                "-V" => a.command = "version".into(),
                _ if arg.starts_with('-') => return Err(format!("unknown option {arg}")),
                _ if a.command.is_empty() => a.command = arg,
                _ => a.rest.push(arg),
            }
            continue;
        };
        let (name, inline) = match flag.split_once('=') {
            Some((n, v)) => (n.to_string(), Some(v.to_string())),
            None => (flag.to_string(), None),
        };
        let mut value = || inline.clone().or_else(|| it.next()).ok_or(format!("--{name} needs a value"));
        match name.as_str() {
            "help" => a.command = "help".into(),
            "version" => a.command = "version".into(),
            "config" => a.config = Some(value()?.into()),
            "json" => a.json = true,
            "dry-run" => a.dry_run = true,
            "non-interactive" => a.non_interactive = true,
            "service" => a.service = true,
            "pause" => a.pause = true,
            "if-missing" => a.if_missing = true,
            _ => match FIELDS.iter().find(|f| f.flag == name) {
                Some(f) => a.settings.push((f.path, value()?)),
                None => return Err(format!("unknown option --{name}")),
            },
        }
    }
    Ok(a)
}

fn help() -> String {
    let mut s = format!(
        "SkylineBiz Health Agent (SBHA) {}\n\n\
         Usage: sbha <command> [options]\n\n\
         Commands:\n\
         \x20 setup                Ask for the web page port, central server and organization\n\
         \x20 configure            Ask for all settings (or use the setting options below)\n\
         \x20 set-password         Set the password for changing settings on the web page\n\
         \x20 limits               Own limits for one disk, drive, backup, service, ...\n\
         \x20                      Example: sbha limits \"space:D:\" warn=10 alert=5\n\
         \x20 web-port [number]    Change the port of the web page\n\
         \x20 status               Check everything now and show the result (also: check)\n\
         \x20 run                  Monitor in the foreground\n\
         \x20 ui                   Open the local web page\n\
         \x20 install-service      Install and start the background service\n\
         \x20 uninstall-service    Stop and remove the background service\n\
         \x20 system-path add|remove <folder>   Used by the installer (Windows)\n\
         \x20 app-entry add|remove Used by the installer: Installed apps and Start menu\n\
         \x20 (no command)         Menu, when started in a terminal\n\n\
         General options:\n\
         \x20 --config <file>      Use another configuration file (default {})\n\
         \x20 --json               status: machine-readable output\n\
         \x20 --dry-run            install-service / uninstall-service: only show the steps\n\
         \x20 --non-interactive    configure: ask nothing\n\
         \x20 --if-missing         setup, set-password, web-port: ask only when it is needed\n\
         \x20 --pause              Wait for Enter before closing\n\
         \x20 --version, --help\n\n\
         Exit codes of status: 0 healthy, 1 critical, 2 warnings only\n",
        env!("CARGO_PKG_VERSION"),
        config::default_path().display()
    );
    let defaults = Config::default().as_value();
    for (g, title) in GROUPS.iter().enumerate() {
        s += &format!("\nSettings for configure - {title}:\n");
        for f in FIELDS.iter().filter(|f| f.group == g) {
            let kind = match f.kind {
                Kind::Bool => "<yes|no>",
                Kind::Num(..) | Kind::Int(..) => "<number>",
                Kind::List => "<a,b,...>",
                _ => "<text>",
            };
            let d = config::show(&defaults, f);
            let d = if d.is_empty() || d == "not set" { String::new() } else { format!(" [{d}]") };
            s += &format!("  {:<42} {}{d}\n", format!("--{} {kind}", f.flag), f.label);
        }
    }
    s
}

pub fn interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// None at end of input.
pub fn ask(prompt: &str) -> Option<String> {
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut s = String::new();
    match std::io::stdin().read_line(&mut s) {
        Ok(n) if n > 0 => Some(s.trim().to_string()),
        _ => None,
    }
}

/// Like `ask`, but the typed text stays invisible.
pub fn ask_hidden(prompt: &str) -> Option<String> {
    platform::echo(false);
    let answer = ask(prompt);
    platform::echo(true);
    println!();
    answer
}

/// Asks twice. None: nothing typed, or end of input.
pub fn ask_password(prompt: &str) -> Option<String> {
    loop {
        let first = ask_hidden(prompt).filter(|p| !p.is_empty())?;
        if first.chars().count() < crate::password::MIN {
            println!("  Too short: at least {} characters, please.", crate::password::MIN);
        } else if ask_hidden("  The same password again: ")? == first {
            return Some(first);
        } else {
            println!("  The two passwords are different. Please try again.");
        }
    }
}

pub fn main(argv: Vec<String>) -> i32 {
    let args = match parse(argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Error: {e}\nRun \"sbha --help\" for the list of options.");
            return 64;
        }
    };
    let code = dispatch(&args);
    if args.pause && interactive() {
        ask("\nPress Enter to close.");
    }
    code
}

fn done(r: Result<(), String>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    }
}

fn dispatch(args: &Args) -> i32 {
    let paths = Paths { config: args.config.clone().unwrap_or_else(config::default_path) };
    if !args.settings.is_empty() && args.command != "configure" {
        eprintln!("Error: setting options only work with \"sbha configure\".");
        return 64;
    }
    match args.command.as_str() {
        "" if interactive() => menu(args, &paths),
        "" | "help" => {
            print!("{}", help());
            0
        }
        "version" => {
            println!("sbha {}", env!("CARGO_PKG_VERSION"));
            0
        }
        "configure" => done(crate::configure::command(args, &paths)),
        "setup" => done(crate::configure::setup(args, &paths)),
        "set-password" => done(crate::configure::set_password(args, &paths)),
        "limits" => done(crate::configure::limits(args, &paths)),
        "web-port" => done(crate::configure::web_port(args, &paths)),
        "status" | "check" => status(args, &paths),
        "run" => done(crate::service::run(args, &paths)),
        "ui" => done(crate::ui::command(&paths)),
        "install-service" => done(crate::service::install(args, &paths)),
        "uninstall-service" => done(crate::service::uninstall(args)),
        #[cfg(windows)]
        "app-entry" => match args.rest.first().map(String::as_str) {
            Some("add") => done(platform::add_app_entry(&Config::load(&paths.config).unwrap_or_default().ui)),
            Some("remove") => done(platform::remove_app_entry()),
            _ => done(Err("use: sbha app-entry add|remove".into())),
        },
        #[cfg(windows)]
        "system-path" => match (args.rest.first().map(String::as_str), args.rest.get(1)) {
            (Some(verb @ ("add" | "remove")), Some(dir)) => done(platform::change_system_path(dir, verb == "add").map(|changed| {
                println!("System PATH: {}", if changed { "updated" } else { "already correct" });
            })),
            _ => done(Err("use: sbha system-path add|remove <folder>".into())),
        },
        other => {
            eprintln!("Error: unknown command {other:?}\nRun \"sbha --help\" for the list of commands.");
            64
        }
    }
}

fn menu(args: &Args, paths: &Paths) -> i32 {
    loop {
        println!("\nSkylineBiz Health Agent (SBHA) {}\n", env!("CARGO_PKG_VERSION"));
        println!("  6) Connect to a central server\n  1) Configure\n  2) Status\n  3) Web page password\n  4) Own limits for single disks, drives and others\n  5) Web page port\n  0) Exit\n");
        match ask("Choose: ").as_deref() {
            Some("1") => {
                done(crate::configure::command(args, paths));
            }
            Some("2") => {
                status(args, paths);
            }
            Some("3") => {
                done(crate::configure::set_password(args, paths));
            }
            Some("4") => {
                done(crate::configure::limits(args, paths));
            }
            Some("5") => {
                done(crate::configure::web_port(args, paths));
            }
            Some("6") => {
                done(crate::configure::setup(args, paths));
            }
            Some("0") | None => return 0,
            _ => println!("Please type a number from 0 to 6."),
        }
    }
}

// ------------------------------------------------------------------ status

/// Live look when we may read the configuration; otherwise (ordinary user) the
/// latest result saved by the service.
fn obtain(paths: &Paths) -> Result<(Snapshot, String), String> {
    let mut engine = Engine::new(paths.clone(), false);
    match std::fs::File::open(&paths.config) {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            let text = std::fs::read_to_string(paths.snapshot())
                .map_err(|_| "no saved result yet. Open the command prompt with \"Run as administrator\" and try again.".to_string())?;
            let s: Snapshot = serde_json::from_str(&text).map_err(|_| "the saved result is damaged".to_string())?;
            let age = crate::util::now() - s.at;
            let mut note = format!("Latest result of the background service, {} old. Run as administrator for a fresh check.", duration(age));
            if age > 3 * s.kuma.ping_interval_seconds as i64 + 60 {
                note += "\nWARNING: this result is old. The background service may not be running.";
            }
            return Ok((s, note));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((engine.look(), format!("Not configured yet ({} does not exist); using default limits.", paths.config.display()))),
        _ => Config::load(&paths.config)?,
    };
    engine.reload();
    let note = if platform::is_admin() { "" } else { "Without administrator rights some disks may not be readable." };
    Ok((engine.look(), note.into()))
}

fn status(args: &Args, paths: &Paths) -> i32 {
    if !args.json {
        eprintln!("Checking, please wait...");
    }
    let (snap, note) = match obtain(paths) {
        Ok(x) => x,
        Err(e) => {
            if args.json {
                println!("{}", serde_json::json!({ "error": e }));
            } else {
                eprintln!("Error: {e}");
            }
            return 1;
        }
    };
    if args.json {
        println!("{}", serde_json::to_string_pretty(&snap).expect("snapshot serialises"));
    } else {
        print!("{}", render(&snap, &note, crate::service::describe()));
    }
    exit_code(&snap)
}

pub fn exit_code(s: &Snapshot) -> i32 {
    let has = |x: Status| s.results.checks.iter().any(|c| c.status == x);
    if has(Status::Critical) { 1 } else if has(Status::Warn) { 2 } else { 0 }
}

pub fn render(s: &Snapshot, note: &str, service: String) -> String {
    let mut o = format!("\nSkylineBiz Health Agent (SBHA) {}\n", s.version);
    if !s.name.is_empty() {
        o += &format!("Computer:  {}\n", s.name);
    }
    for c in &s.results.cpus {
        o += &format!("Processor: {}\n", c.text());
    }
    o += &format!("Time:      {}\nService:   {service}\nOverall:   {}\n", s.time, s.verdict);
    if !note.is_empty() {
        o += &format!("Note:      {}\n", note.replace('\n', "\n           "));
    }
    let row = |c: &checks::Check| {
        let limit = if c.threshold.is_empty() || c.status == Status::Ok && c.threshold.starts_with("must") { String::new() } else { format!("  [{}]", c.threshold) };
        format!("  {:<9} {:<22} {}{limit}\n", c.status.word(), c.label, c.value)
    };
    o += "\nHARD DISK HEALTH\n";
    for d in &s.results.disks {
        let x = &d.data;
        o += &format!("  {}\n    {}\n", d.title(), d.details());
        match d.health_percent {
            Some(h) => o += &format!("    Health          {}%\n", num(h)),
            None => o += &format!("    Health          unknown: {}\n", d.note),
        }
        for f in &d.findings {
            o += &format!("      -{:<5} {}\n", format!("{}%", num(f.points)), f.text);
        }
        let mut line = |label: &str, v: Option<String>| {
            if let Some(v) = v {
                o += &format!("    {label:<15} {v}\n");
            }
        };
        line("Temperature", x.temperature_c.map(|t| format!("{}C", num(t))));
        if x.reallocated.is_some() || x.pending.is_some() {
            let n = |v: Option<u64>| v.map(|v| v.to_string()).unwrap_or("-".into());
            line("Bad sectors", Some(format!("{} reallocated, {} pending, {} offline-uncorrectable", n(x.reallocated), n(x.pending), n(x.offline_uncorrectable))));
        }
        line("Media errors", x.media_errors.map(|v| v.to_string()));
        line("Wear used", x.wear_percent.map(|v| format!("{v}%")));
        line("Spare", x.spare_percent.map(|v| format!("{v}%")));
        line("Powered on", x.power_on_hours.map(|h| format!("{h} hours")));
        line("Error log", x.error_log_total.map(|t| format!("{t} entries in total, {} recent ones point to the disk", x.error_log.unwrap_or(0))));
        line("Life left", d.life_estimate.clone());
        for n in &d.notes {
            line("Also seen", Some(n.clone()));
        }
        for g in &d.growth {
            line("Growth", Some(g.clone()));
        }
    }
    for g in [checks::G_DISK, checks::G_SPACE, checks::G_SYSTEM, checks::G_SERVICES, checks::G_NETWORK] {
        let rows: Vec<_> = s.results.checks.iter().filter(|c| c.group == g).collect();
        if g != checks::G_DISK && !rows.is_empty() {
            o += &format!("\n{}\n", g.to_uppercase());
        }
        for c in rows {
            let c = &checks::Check { label: short(&c.label), ..c.clone() };
            if let (true, Some(h)) = (c.id.starts_with("disk:"), c.value.split(" (").next()) {
                // The reasons are already listed under the disk.
                o += &row(&checks::Check { value: h.to_string(), ..c.clone() });
            } else {
                o += &row(c);
            }
        }
    }
    let tool = match &s.results.smartctl {
        Some(t) => format!("{} (version {})", t.path, t.version),
        None => "NOT FOUND".into(),
    };
    o += &format!("\nsmartctl: {tool}\n");
    let k = &s.kuma;
    o += "\nUPTIME KUMA\n";
    if k.configured {
        o += &format!("  Push URL:   {}\n  Heartbeat:  every {}s\n", k.url, k.ping_interval_seconds);
        o += &format!("  Silence:    alert after {}h (Kuma Heartbeat Interval = {}, Retries = 0)\n", k.silence_grace_hours, k.heartbeat_interval_setting);
        o += &match &k.last_push {
            None => "  Last push:  none yet\n".to_string(),
            Some(p) if p.ok => format!("  Last push:  {} delivered, status {}\n              {}\n", crate::util::fmt_time(p.at), if p.up { "up" } else { "DOWN" }, p.message),
            Some(p) => format!("  Last push:  {} FAILED: {}\n  Last success: {}\n", crate::util::fmt_time(p.at), p.error, k.last_success.as_deref().unwrap_or("never")),
        };
    } else {
        o += "  Not used. To send alerts there: sbha configure\n";
    }
    let c = &s.server;
    o += "\nCENTRAL SERVER\n";
    if c.configured {
        o += &format!("  Server:       {}\n  Organization: {}\n  State:        {}\n", c.url, c.organization, crate::central::words(c));
        if let Some(p) = &c.last {
            o += &format!("  Last report:  {} {}\n", crate::util::fmt_time(p.at), if p.ok { "delivered".into() } else { format!("FAILED: {}", p.error) });
        }
        if c.queued > 0 {
            o += &format!("  Kept to send: {} readings\n", c.queued);
        }
    } else {
        o += "  Not used. To connect this computer: sbha setup\n";
    }
    if !s.confirmed_failures.is_empty() {
        o += "\nCONFIRMED FAILURES (reported)\n";
        for f in &s.confirmed_failures {
            o += &format!("  {f}\n");
        }
    }
    o + "\n"
}

/// "Disk0 <model> <drives> health" is too long for a table: "Disk0 health".
fn short(label: &str) -> String {
    match (label.starts_with("Disk"), label.split_once(' '), label.rsplit_once(' ')) {
        (true, Some((a, _)), Some((_, b))) => format!("{a} {b}"),
        _ => label.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Args, String> {
        parse(s.split_whitespace().map(String::from).collect())
    }

    #[test]
    fn parses_spec_example() {
        let a = p("configure --non-interactive --kuma-url https://k/api/push/x --disk-health-min-percent 80 --disk-free-min-percent=10 --disk-free-min-gb 100").unwrap();
        assert!(a.non_interactive && a.command == "configure" && a.settings.len() == 4);
        assert_eq!(a.settings[3], ("disk_free.critical_gb", "100".into()));
        assert!(p("status --nope").is_err() && p("configure --name").is_err());
    }

    #[test]
    fn help_lists_every_flag() {
        let h = help();
        for f in FIELDS {
            assert!(h.contains(&format!("--{} ", f.flag)), "{}", f.flag);
        }
    }

    #[test]
    fn exit_codes() {
        let mut s = Snapshot::default();
        assert_eq!(exit_code(&s), 0);
        for (st, want) in [(Status::Unknown, 0), (Status::Warn, 2), (Status::Critical, 1)] {
            s.results.checks.push(checks::Check { id: "x".into(), group: "System".into(), label: "x".into(), status: st, value: String::new(), threshold: String::new() });
            assert_eq!(exit_code(&s), want);
        }
    }
}
