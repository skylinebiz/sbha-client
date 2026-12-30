//! `sbha configure`: interactive questions or command-line options.

use crate::cli::{ask, interactive, Args};
use crate::config::{field, from_value, set_text, show, Config, Field, Kind, FIELDS, GROUPS};
use crate::engine::{Engine, Paths, Snapshot};
use crate::util::num;
use crate::{limits, platform};
use std::net::SocketAddr;
use toml::Value;

/// False: a new window with administrator rights does the work.
fn allowed(args: &Args, ask_questions: bool, again: &str) -> Result<bool, String> {
    if cfg!(windows) && args.config.is_none() && !platform::is_admin() {
        if ask_questions && platform::run_elevated(again) {
            println!("This continues in the new administrator window.");
            return Ok(false);
        }
        return Err("changing the configuration needs administrator rights. Open the command prompt with \"Run as administrator\".".into());
    }
    Ok(true)
}

/// Saving makes administrators the owner of the file. So a file that somebody
/// else put there is cleaned first, or it would look trustworthy afterwards.
fn load(args: &Args, paths: &Paths) -> Result<Config, String> {
    if std::fs::metadata(&paths.config).is_err() {
        return Ok(Config::default());
    }
    let trusted = args.config.is_some() || !platform::is_admin() || platform::owned_by_admins(&paths.config);
    Ok(crate::service::load_checked(paths, trusted)?.0)
}

fn store(args: &Args, paths: &Paths, cfg: &Config) -> Result<(), String> {
    if let Some(dir) = paths.config.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        if args.config.is_none() {
            platform::secure_data_dir(dir);
        }
    }
    cfg.save(&paths.config)
}

/// `sbha set-password`; the installer adds --if-missing.
pub fn set_password(args: &Args, paths: &Paths) -> Result<(), String> {
    if !interactive() && !args.if_missing {
        return Err("set-password needs a terminal. In scripts use: sbha configure --non-interactive --ui-password <password>".into());
    }
    if !allowed(args, interactive(), "set-password --pause")? {
        return Ok(());
    }
    let mut cfg = load(args, paths)?;
    let has = !cfg.ui.password.is_empty();
    if args.if_missing && (has || !cfg.ui.enabled) {
        if has {
            println!("The web page password is kept. To change it: sbha set-password");
        }
        return Ok(());
    }
    println!("\nPassword for the web page http://{}\nEveryone on this computer can look at the page. Changing settings there needs\nthis password (at least {} characters; nothing is shown while you type).", cfg.ui.bind, crate::password::MIN);
    let prompt = if has { "  New password (Enter = keep the present one): " } else { "  Password (Enter = none, settings on the page stay locked): " };
    match interactive().then(|| crate::cli::ask_password(prompt)).flatten() {
        Some(p) => {
            cfg.ui.password = crate::password::create(&p)?;
            store(args, paths, &cfg)?;
            println!("The web page password is set.");
        }
        None if has => println!("The password was not changed."),
        None => println!("No password: the web page only shows results. To set one later: sbha set-password"),
    }
    Ok(())
}

fn last_result(paths: &Paths) -> Snapshot {
    let saved = std::fs::read_to_string(paths.snapshot()).ok().and_then(|t| serde_json::from_str(&t).ok());
    saved.unwrap_or_else(|| {
        println!("Looking for disks and other components, please wait...");
        let mut e = Engine::new(paths.clone(), false);
        e.reload();
        e.look()
    })
}

fn describe_limit(cfg: &Config, id: &str) -> String {
    let l = cfg.limit(id).cloned().unwrap_or_default();
    if l.ignore {
        return "not checked".into();
    }
    let mut parts: Vec<String> = limits::numbers(cfg, id)
        .iter()
        .map(|(_, label, unit, own, shared, _)| format!("{} {}{}{unit}{}", label.to_lowercase(), num(own.unwrap_or(*shared)), if unit.len() > 2 { " " } else { "" }, if own.is_some() { " (own)" } else { "" }))
        .collect();
    if l.only_warn {
        parts.push("only warns".into());
    }
    if parts.is_empty() { "alerts when it fails".into() } else { parts.join(", ") }
}

/// `sbha limits`: a list, or changes such as `sbha limits "space:D:" warn=10 alert=5`.
pub fn limits(args: &Args, paths: &Paths) -> Result<(), String> {
    if !allowed(args, interactive() && args.rest.is_empty(), "limits --pause")? {
        return Ok(());
    }
    let mut cfg = load(args, paths)?;
    let snap = last_result(paths);
    let list = limits::components(&cfg, Some(&snap));
    let change = |cfg: &mut Config, id: &str, values: &[String]| -> Result<(), String> {
        let title = list.iter().find(|c| c.id.eq_ignore_ascii_case(id)).map(|c| c.title.as_str()).unwrap_or("");
        for v in values {
            if v == "default" {
                cfg.limits.retain(|l| !l.item.eq_ignore_ascii_case(id));
                continue;
            }
            let (key, text) = v.split_once('=').ok_or(format!("{v:?} is not understood. Example: warn=10 alert=5, or: default"))?;
            cfg.set_limit(id, key.trim(), text, title)?;
        }
        cfg.validate()
    };
    if let Some((id, values)) = args.rest.split_first() {
        if values.is_empty() {
            return Err("say what to change, for example: warn=10 alert=5 (also warn_gb, alert_gb, check=no, only_warn=yes, default)".into());
        }
        change(&mut cfg, id, values)?;
        store(args, paths, &cfg)?;
        println!("Saved. {id} = {}", describe_limit(&cfg, id));
        return Ok(());
    }
    loop {
        println!("\nEach component and its limits. Without own limits, the shared settings count.\n");
        for (i, c) in list.iter().enumerate() {
            if i == 0 || list[i - 1].title != c.title {
                println!("  {}{}", c.title, if c.present { "" } else { " (not checked or not connected now)" });
            }
            println!("    {:>2}) {:<24} {}\n        {}", i + 1, c.label, describe_limit(&cfg, &c.id), c.id);
        }
        if list.is_empty() {
            println!("  Nothing found yet.");
        }
        if !interactive() || list.is_empty() {
            return Ok(());
        }
        let Some(a) = ask("\nNumber to change (Enter = finish): ").filter(|a| !a.is_empty()) else { return Ok(()) };
        let Some(c) = a.parse::<usize>().ok().and_then(|n| list.get(n.wrapping_sub(1))) else {
            println!("Please type a number from the list.");
            continue;
        };
        println!("\n{} - {}\nPress Enter to keep a value, - to use the shared one.", c.title, c.label);
        let own = cfg.limit(&c.id).cloned().unwrap_or_default();
        let mut values = vec![];
        let word = |b: bool| if b { "yes" } else { "no" }.to_string();
        let mut asks = vec![("check", "Check it".to_string(), word(!own.ignore))];
        asks.extend(limits::numbers(&cfg, &c.id).into_iter().map(|(k, l, u, own, shared, _)| (k, format!("{l} ({u})"), own.map(num).unwrap_or(format!("shared: {}", num(shared))))));
        asks.push(("only_warn", "Only warn, never alert".into(), word(own.only_warn)));
        for (key, label, now) in asks {
            match ask(&format!("  {label} [{now}]: ")).as_deref() {
                None => return Err("input ended, nothing was saved".into()),
                Some("") => {}
                Some("-") => values.push(format!("{key}=")),
                Some(v) => values.push(format!("{key}={v}")),
            }
        }
        let mut new = cfg.clone();
        match change(&mut new, &c.id, &values).and_then(|_| store(args, paths, &new)) {
            Ok(()) => {
                cfg = new;
                println!("Saved.");
            }
            Err(e) => println!("Not saved: {e}"),
        }
    }
}

/// Connecting as well as binding: Windows lets two programs share a port when
/// one listens on all addresses and the other on 127.0.0.1.
pub fn port_free(a: SocketAddr) -> bool {
    let to = if a.ip().is_unspecified() { SocketAddr::from(([127, 0, 0, 1], a.port())) } else { a };
    std::net::TcpStream::connect_timeout(&to, std::time::Duration::from_millis(300)).is_err() && std::net::TcpListener::bind(a).is_ok()
}

/// `sbha web-port [number]`; the installer runs it while the service is stopped.
pub fn web_port(args: &Args, paths: &Paths) -> Result<(), String> {
    if !allowed(args, interactive() && args.rest.is_empty(), "web-port --pause")? {
        return Ok(());
    }
    let mut cfg = load(args, paths)?;
    let now: SocketAddr = cfg.ui.bind.parse().map_err(|_| "the web page address in the configuration is not valid")?;
    let at = |p: u16| SocketAddr::new(now.ip(), p);
    // While our own service runs, the present port is of course in use.
    let ours = crate::ui::is_sbha(now);
    let free = |p: u16| (p == now.port() && ours) || port_free(at(p));
    if args.if_missing && (!cfg.ui.enabled || free(now.port())) {
        return Ok(());
    }
    let number = |t: &str| t.trim().parse::<u16>().ok().filter(|p| *p >= 1024).ok_or(format!("{t:?} is not a port number from 1024 to 65535"));
    let chosen = if let Some(t) = args.rest.first() {
        let p = number(t)?;
        if !free(p) {
            return Err(format!("port {p} is used by another program"));
        }
        p
    } else {
        let next = if free(now.port()) { now.port() } else { (9717..9900).chain(49200..49300).find(|p| free(*p)).ok_or("no free port found")? };
        if next != now.port() {
            println!("\nPort {} of the web page is used by another program.", now.port());
        }
        loop {
            if !interactive() {
                break next;
            }
            match ask(&format!("\nPort of the local web page [{next}]: ")).as_deref() {
                None | Some("") => break next,
                Some(t) => match number(t) {
                    Ok(p) if free(p) => break p,
                    Ok(p) => println!("Port {p} is used by another program. Please choose another one."),
                    Err(e) => println!("{e}."),
                },
            }
        }
    };
    if chosen != now.port() {
        cfg.ui.bind = at(chosen).to_string();
        store(args, paths, &cfg)?;
        #[cfg(windows)]
        if args.config.is_none() && !args.if_missing && platform::app_entry_exists() {
            platform::add_app_entry(&cfg.ui)?;
        }
    }
    println!("Web page: {}", crate::ui::address(&cfg.ui.bind));
    Ok(())
}

/// `sbha setup`: the three questions of an installation. Everything else is
/// set on the web page or on the central server.
pub fn setup(args: &Args, paths: &Paths) -> Result<(), String> {
    if !interactive() && !args.if_missing {
        return Err("setup needs a terminal. In scripts use: sbha configure --non-interactive --organization <name> [--server-url <address>]".into());
    }
    if !allowed(args, interactive(), "setup --pause")? {
        return Ok(());
    }
    web_port(args, paths)?;
    let mut cfg = load(args, paths)?;
    // Every file since version 0.2 has this section, so an upgrade asks once.
    let asked = std::fs::read_to_string(&paths.config).is_ok_and(|t| t.lines().any(|l| l.trim() == "[server]"));
    if !interactive() || args.if_missing && asked {
        return Ok(());
    }
    let again = "input ended, nothing was saved";
    println!("\nCentral server: shows all computers of your organization on one page.");
    loop {
        let present = if cfg.server.url.is_empty() { crate::central::DEFAULT_URL } else { &cfg.server.url };
        let a = ask(&format!("Address of the central server [{present}]: ")).ok_or(again)?;
        match crate::central::normalise_url(if a.is_empty() { present } else { &a }) {
            Ok(u) => break cfg.server.url = u,
            Err(e) => println!("  {e}."),
        }
    }
    loop {
        let present = cfg.server.organization.clone();
        let hint = if present.is_empty() { "Enter = none, use this computer without a central server".into() } else { format!("{present}, - for none") };
        let a = ask(&format!("Name of your organization there [{hint}]: ")).ok_or(again)?;
        let name = match a.as_str() {
            "" => present,
            "-" => String::new(),
            a => a.split_whitespace().collect::<Vec<_>>().join(" "),
        };
        cfg.server.organization = name;
        store(args, paths, &cfg)?;
        if !cfg.server.on() {
            println!("No central server. To connect later: sbha setup");
            break;
        }
        let i = crate::central::info(&cfg, paths, &Default::default());
        if i.state == "waiting" || i.state == "connected" {
            println!("This computer already belongs to {}: {}.", i.organization, crate::central::words(&i));
            break;
        }
        println!("Connecting...");
        crate::central::forget(paths);
        match crate::central::join(&cfg, paths) {
            Ok(Ok(id)) => {
                println!("\n  This computer now waits at the organization \"{}\".\n  An administrator must accept it on {}\n  The code there must be:  {}\n", id.organization, id.url, id.pair);
                break;
            }
            Ok(Err(e)) => {
                println!("  {e}");
                cfg.server.organization.clear();
            }
            Err(e) => {
                println!("  {e}.\n  The settings are saved; the service tries again by itself.");
                break;
            }
        }
    }
    Ok(())
}

pub fn command(args: &Args, paths: &Paths) -> Result<(), String> {
    let ask_questions = !args.non_interactive && args.settings.is_empty();
    if ask_questions && !interactive() {
        return Err("configure needs a terminal, or use --non-interactive with setting options (see sbha --help)".into());
    }
    if !allowed(args, ask_questions, "configure --pause")? {
        return Ok(());
    }
    let mut v = load(args, paths)?.as_value();
    for (path, text) in &args.settings {
        set_text(&mut v, field(path).expect("flag table"), text)?;
    }
    // Giving a path is a clear wish to have the check.
    let given = |p: &str| args.settings.iter().any(|(k, _)| *k == p);
    if given("backup.path") && !given("backup.enabled") {
        set_text(&mut v, field("backup.enabled").unwrap(), "yes")?;
    }
    if ask_questions {
        questions(&mut v)?;
    }
    let cfg = from_value(v)?;
    store(args, paths, &cfg)?;
    println!("\nSaved: {}\nThe background service uses the new settings from its next check.", paths.config.display());
    if !cfg.kuma.url.is_empty() || !cfg.server.on() {
        print!("{}", kuma_help(&cfg));
    }
    if crate::ui::exposed(&cfg) {
        println!("WARNING: other computers can look at the web page without a token. Set ui-token.");
    }
    Ok(())
}

pub fn kuma_help(cfg: &Config) -> String {
    format!(
        "\nIn Uptime Kuma, use exactly these settings for this computer's monitor:\n\
         \x20 Monitor Type        Push\n\
         \x20 Heartbeat Interval  {}   (seconds = {} hours of silence)\n\
         \x20 Retries             0\n\
         A confirmed failure is reported at once; a computer that is only switched\n\
         off or offline causes an alert after {} hours.\n{}",
        cfg.kuma_heartbeat_interval(),
        cfg.kuma.silence_grace_hours,
        cfg.kuma.silence_grace_hours,
        if cfg.kuma.url.is_empty() && !cfg.server.on() { "\nWARNING: neither a central server nor Uptime Kuma is set, so nobody will be alerted.\n" } else { "" }
    )
}

fn question(v: &mut Value, f: &Field) -> Result<(), String> {
    if f.kind == Kind::Password {
        if let Some(p) = crate::cli::ask_password(&format!("  {} [{}, Enter = keep]: ", f.label, show(v, f))) {
            set_text(v, f, &p)?;
        }
        return Ok(());
    }
    loop {
        let current = show(v, f);
        let clear = matches!(f.kind, Kind::Text | Kind::Secret | Kind::List) && !current.is_empty() && current != "not set";
        let hint = if clear { ", - to clear" } else { "" };
        let answer = ask(&format!("  {} [{current}{hint}]: ", f.label)).ok_or("input ended, nothing was saved")?;
        let answer = match answer.as_str() {
            "" => return Ok(()),
            "-" if clear => "",
            a => a,
        };
        match set_text(v, f, answer) {
            Ok(()) => return Ok(()),
            Err(e) => println!("  {e}. Please try again."),
        }
    }
}

fn questions(v: &mut Value) -> Result<(), String> {
    println!("\nSkylineBiz Health Agent - configuration\nPress Enter to keep the value in [brackets].");
    for (g, title) in GROUPS.iter().enumerate() {
        println!("\n{}. {title}", g + 1);
        let fields: Vec<&Field> = FIELDS.iter().filter(|f| f.group == g).collect();
        if g > 0 {
            for f in &fields {
                let s = show(v, f);
                println!("     {:<58} {}", f.label, if s.is_empty() { "-" } else { &s });
            }
            let a = ask("  Change any of these? [y/N]: ").ok_or("input ended, nothing was saved")?;
            if !matches!(a.to_ascii_lowercase().as_str(), "y" | "yes") {
                continue;
            }
        }
        loop {
            let backup = v.clone();
            for f in &fields {
                question(v, f)?;
            }
            match from_value(v.clone()) {
                Ok(_) => break,
                Err(e) => {
                    println!("\n  These values do not fit together: {e}\n  Please go through this group again.\n");
                    *v = backup;
                }
            }
        }
    }
    Ok(())
}

