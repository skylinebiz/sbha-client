//! Local web page. Localhost only by default, no external files.

use crate::config::{field, set_text, show, Config, Kind, FIELDS, GROUPS};
use crate::engine::{Engine, Paths, LATEST, STOP};
use crate::password::{same, Guard, Refused};
use crate::util::log;
use serde_json::{json, Value};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Request, Response, Server};

const PAGE: &str = include_str!("../assets/ui.html");
static GUARD: Mutex<Guard> = Mutex::new(Guard::new());

pub fn exposed(cfg: &Config) -> bool {
    cfg.ui.enabled && cfg.ui.token.is_empty() && cfg.ui.bind.parse::<SocketAddr>().is_ok_and(|a| !a.ip().is_loopback())
}

fn warn_if_exposed(cfg: &Config) {
    if exposed(cfg) {
        log("WARNING! other computers can look at the web page without a token. Set ui.token.");
    }
}

/// For the browser: 0.0.0.0 means "all addresses" and cannot be opened.
pub fn address(bind: &str) -> String {
    match bind.parse::<SocketAddr>() {
        Ok(a) if a.ip().is_unspecified() => format!("http://127.0.0.1:{}", a.port()),
        _ => format!("http://{bind}"),
    }
}

/// Whether the program answering there is SBHA itself.
pub fn is_sbha(a: SocketAddr) -> bool {
    use std::io::{Read, Write};
    let to: SocketAddr = address(&a.to_string())[7..].parse().unwrap_or(a);
    let limit = Duration::from_secs(2);
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&to, limit) else { return false };
    let _ = s.set_read_timeout(Some(limit));
    let mut text = vec![];
    let _ = s.write_all(format!("GET / HTTP/1.0\r\nHost: {to}\r\nConnection: close\r\n\r\n").as_bytes());
    let _ = s.take(4096).read_to_end(&mut text);
    String::from_utf8_lossy(&text).contains("<title>SkylineBiz Health Agent (SBHA)</title>")
}

/// Runs beside the monitor; follows changes of the [ui] settings.
pub fn serve_configured(paths: &Paths) {
    let mut complained = String::new();
    while !STOP.load(Ordering::Relaxed) {
        let cfg = Config::load(&paths.config).unwrap_or_default();
        if cfg.ui.enabled {
            match Server::http(&cfg.ui.bind) {
                Ok(s) => {
                    complained.clear();
                    log(&format!("web page: http://{}", cfg.ui.bind));
                    warn_if_exposed(&cfg);
                    serve(&s, paths, &cfg);
                    continue;
                }
                Err(e) if complained != cfg.ui.bind => {
                    log(&format!("web page not available on {}: {e}", cfg.ui.bind));
                    complained = cfg.ui.bind.clone();
                }
                Err(_) => {}
            }
        }
        for _ in 0..25 {
            if !STOP.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

/// Returns when stopping or when the [ui] settings changed.
fn serve(server: &Server, paths: &Paths, started: &Config) {
    let mut idle = 0;
    while !STOP.load(Ordering::Relaxed) {
        match server.recv_timeout(Duration::from_millis(500)) {
            Ok(Some(rq)) => handle(rq, paths, &started.ui.token),
            Ok(None) => {}
            Err(_) => return,
        }
        idle += 1;
        if idle % 10 == 0 && Config::load(&paths.config).is_ok_and(|c| c.ui != started.ui) {
            return;
        }
    }
}

pub fn command(paths: &Paths) -> Result<(), String> {
    let cfg = match Config::load(&paths.config) {
        Ok(c) => c,
        // An ordinary user cannot read the configuration, but the service's page
        // still works, at the address in the saved result.
        Err(_) => {
            let mut c = Config::default();
            let saved = std::fs::read_to_string(paths.snapshot()).ok().and_then(|t| serde_json::from_str::<crate::engine::Snapshot>(&t).ok());
            c.ui.bind = saved.map(|s| s.web).filter(|w| w.parse::<SocketAddr>().is_ok()).unwrap_or(c.ui.bind);
            c
        }
    };
    let url = address(&cfg.ui.bind);
    let server = match Server::http(&cfg.ui.bind) {
        Ok(s) => s,
        Err(_) => {
            println!("The SBHA web page is already running: {url}");
            crate::platform::open_browser(&url);
            return Ok(());
        }
    };
    crate::util::log_to(std::env::temp_dir().join("sbha-ui.log"), true);
    warn_if_exposed(&cfg);
    println!("SBHA web page: {url}\nThis window only shows results; the background service sends the alerts.\nPress Ctrl+C to end.");
    let mut engine = Engine::new(paths.clone(), false);
    std::thread::spawn(move || engine.run());
    crate::platform::open_browser(&url);
    serve(&server, paths, &cfg);
    Ok(())
}

fn header<'a>(rq: &'a Request, name: &str) -> Option<&'a str> {
    rq.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str())
}

/// A web site can point its own name at 127.0.0.1 (DNS rebinding). Such requests
/// carry that name in "Host", so only addresses and "localhost" are accepted.
pub fn host_allowed(host: &str) -> bool {
    let h = host.trim();
    let name = if h.starts_with('[') { h.trim_start_matches('[').split(']').next().unwrap_or("") } else { h.split(':').next().unwrap_or("") };
    name.eq_ignore_ascii_case("localhost") || name.parse::<IpAddr>().is_ok()
}

fn handle(mut rq: Request, paths: &Paths, token: &str) {
    let path = rq.url().split('?').next().unwrap_or("").to_string();
    let api = path.starts_with("/api/");
    let (code, kind, body) = if token.is_empty() && !header(&rq, "Host").is_some_and(host_allowed) {
        (403, "text/plain", "Open this page by its address, for example http://127.0.0.1:9717".to_string())
    } else if api && !token.is_empty() && !same(header(&rq, "X-SBHA-Token").unwrap_or("").as_bytes(), token.as_bytes()) {
        (401, "application/json", json!({"error": "token needed"}).to_string())
    } else {
        match (rq.method().clone(), path.as_str()) {
            (Method::Get, "/") => (200, "text/html; charset=utf-8", PAGE.to_string()),
            (Method::Get, "/api/status") => {
                let snap = LATEST.lock().unwrap_or_else(|e| e.into_inner()).clone();
                (200, "application/json", serde_json::to_string(&snap).unwrap_or_default())
            }
            (Method::Get, "/api/config") => match describe(paths) {
                Ok(v) => (200, "application/json", v.to_string()),
                Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
            },
            // The extra header cannot be sent by a form on another web site.
            (Method::Post, "/api/config") if header(&rq, "X-SBHA").is_some() => {
                let mut text = String::new();
                let _ = std::io::Read::read_to_string(&mut std::io::Read::take(rq.as_reader(), 65536), &mut text);
                match save(paths, &text, &GUARD) {
                    Ok(()) => (200, "application/json", json!({"ok": true}).to_string()),
                    Err((code, e)) => (code, "application/json", json!({ "error": e }).to_string()),
                }
            }
            _ => (404, "text/plain", "not found".to_string()),
        }
    };
    let mut r = Response::from_string(body).with_status_code(code);
    for (k, v) in [
        ("Content-Type", kind),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        ("X-Frame-Options", "DENY"),
        ("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'"),
    ] {
        r.add_header(Header::from_bytes(k, v).expect("static header"));
    }
    let _ = rq.respond(r);
}

pub fn describe(paths: &Paths) -> Result<Value, String> {
    let cfg = if paths.config.exists() { Config::load(&paths.config)? } else { Config::default() };
    let snap = LATEST.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let components = crate::limits::describe(&cfg, snap.as_ref());
    let v = cfg.as_value();
    let fields: Vec<Value> = FIELDS
        .iter()
        .map(|f| {
            let kind = match f.kind {
                Kind::Bool => "bool",
                Kind::Num(..) | Kind::Int(..) => "number",
                Kind::Secret | Kind::Password => "secret",
                Kind::List | Kind::Text => "text",
            };
            let mut j = json!({"path": f.path, "label": f.label, "kind": kind, "group": f.group, "value": show(&v, f), "editable": f.ui});
            let (min, max, step) = match f.kind {
                Kind::Num(a, b) => (json!(a), json!(b), json!("any")),
                Kind::Int(a, b) => (json!(a), json!(b), json!(1)),
                _ => return j,
            };
            j["min"] = min;
            j["max"] = max;
            j["step"] = step;
            j
        })
        .collect();
    Ok(json!({"groups": GROUPS, "fields": fields, "exposed": exposed(&cfg), "locked": cfg.ui.password.is_empty(), "components": components}))
}

#[derive(serde::Deserialize)]
struct Change {
    #[serde(default)]
    password: String,
    changes: serde_json::Map<String, Value>,
}

/// Everybody on the computer can reach this, so nothing changes without the
/// password. No password set means: no changes here at all.
pub fn save(paths: &Paths, body: &str, guard: &Mutex<Guard>) -> Result<(), (u16, String)> {
    let bad = |e: String| (400, e);
    let rq: Change = serde_json::from_str(body).map_err(|_| bad("invalid request".into()))?;
    let cfg = if paths.config.exists() { Config::load(&paths.config).map_err(bad)? } else { Config::default() };
    if cfg.ui.password.is_empty() {
        return Err((403, "Settings are locked. An administrator can set a password with: sbha set-password".into()));
    }
    guard.lock().unwrap_or_else(|e| e.into_inner()).check(&rq.password, &cfg.ui.password, Instant::now()).map_err(|r| match r {
        Refused::Wrong => (403, "Wrong password. Nothing was saved.".into()),
        Refused::Wait(s) => (429, format!("Too many wrong passwords. Try again in {s} seconds.")),
    })?;
    let mut v = cfg.as_value();
    let mut own = vec![];
    for (path, value) in &rq.changes {
        let text = value.as_str().ok_or_else(|| bad("invalid request".into()))?;
        // "limits|<component>|<value>"; a web address may contain | itself.
        if let Some((item, key)) = path.strip_prefix("limits|").and_then(|p| p.rsplit_once('|')) {
            own.push((item, key, text));
            continue;
        }
        let f = field(path).ok_or_else(|| bad(format!("unknown setting {path}")))?;
        if !f.ui {
            return Err(bad(format!("{}: only an administrator can change this, with \"sbha configure\"", f.label)));
        }
        set_text(&mut v, f, text).map_err(bad)?;
    }
    let mut new: Config = v.try_into().map_err(|e: toml::de::Error| bad(e.to_string()))?;
    let snap = LATEST.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let known = crate::limits::components(&cfg, snap.as_ref());
    for (item, key, text) in own {
        let title = known.iter().find(|c| c.id.eq_ignore_ascii_case(item)).map_or("", |c| &c.title);
        new.set_limit(item, key, text, title).map_err(bad)?;
    }
    new.save(&paths.config).map_err(bad)?;
    log(&format!("configuration changed on the web page: {}", rq.changes.keys().cloned().collect::<Vec<_>>().join(", ")));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_used_port_is_noticed() {
        let taken = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let local = SocketAddr::from(([127, 0, 0, 1], taken.local_addr().unwrap().port()));
        assert!(!crate::configure::port_free(local) && !is_sbha(local));
        drop(taken);
        assert!(crate::configure::port_free(local));
        assert_eq!((address("0.0.0.0:80"), address("127.0.0.1:9717")), ("http://127.0.0.1:80".into(), "http://127.0.0.1:9717".into()));
    }

    #[test]
    fn rejects_foreign_host_names() {
        for ok in ["127.0.0.1:9717", "localhost:9717", "[::1]:9717", "192.168.1.4:9717"] {
            assert!(host_allowed(ok), "{ok}");
        }
        for bad in ["evil.example:9717", "127.0.0.1.evil.example", "", "localhost.evil"] {
            assert!(!host_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn saves_changes_only_with_the_password_and_protects_admin_settings() {
        let dir = std::env::temp_dir().join(format!("sbha-ui-{}", std::process::id()));
        let p = Paths { config: dir.join("config.toml") };
        let g = Mutex::new(Guard::new());
        let put = |pw: &str, changes: &str| save(&p, &format!(r#"{{"password":"{pw}","changes":{changes}}}"#), &g);
        let cpu = r#"{"cpu.enabled":"no"}"#;

        // No configuration, or no password: locked, also for an empty password.
        assert_eq!(put("", cpu).unwrap_err().0, 403);
        Config::default().save(&p.config).unwrap();
        assert_eq!(put("", cpu).unwrap_err().0, 403);
        assert_eq!(describe(&p).unwrap()["locked"], true);

        let mut c = Config::default();
        c.ui.password = crate::password::create("open sesame").unwrap();
        c.save(&p.config).unwrap();
        for wrong in ["", "Open Sesame", c.ui.password.as_str()] {
            assert_eq!(put(wrong, cpu).unwrap_err().0, 403);
        }
        assert_eq!(save(&p, r#"{"changes":{"cpu.enabled":"no"}}"#, &g).unwrap_err().0, 403);
        assert_eq!(save(&p, cpu, &g).unwrap_err().0, 400);
        assert_eq!(Config::load(&p.config).unwrap(), c);

        put("open sesame", r#"{"kuma.url":"https://k/api/push/SeCrEt","disk_free.critical_gb":"100","cpu.enabled":"no"}"#).unwrap();
        let c = Config::load(&p.config).unwrap();
        assert!(c.disk_free.critical_gb == 100.0 && !c.cpu.enabled && c.kuma.url.ends_with("SeCrEt"));
        let shown = describe(&p).unwrap();
        assert!(!shown.to_string().contains("SeCrEt") && !shown.to_string().contains("pbkdf2") && shown["locked"] == false);
        for no in [r#"{"disk_health.smartctl_path":"C:\\evil.exe"}"#, r#"{"ui.password":"mine now 123"}"#, r#"{"ui.token":""}"#, r#"{"cpu.warn_percent":"999"}"#] {
            assert_eq!(put("open sesame", no).unwrap_err().0, 400, "{no}");
        }
        assert_eq!(Config::load(&p.config).unwrap(), c);

        put("open sesame", r#"{"limits|disk:A1|warn":"40","limits|disk:A1|alert":"10","limits|http:http://x/?a|b|only_warn":"yes"}"#).unwrap();
        let c = Config::load(&p.config).unwrap();
        assert_eq!(c.levels("disk:A1", 50.0, 25.0), (40.0, 10.0));
        assert!(c.limit("http:http://x/?a|b").unwrap().only_warn);
        assert!(describe(&p).unwrap()["components"].as_array().unwrap().iter().any(|x| x["id"] == "disk:A1" && x["numbers"][0]["value"] == "40"));
        for no in [r#"{"limits|disk:A1|alert":"90"}"#, r#"{"limits|disk:A1|smartctl_path":"x"}"#, r#"{"limits|cpu|warn":"3"}"#] {
            assert_eq!(put("open sesame", no).unwrap_err().0, 400, "{no}");
        }
        assert_eq!(Config::load(&p.config).unwrap(), c);

        for _ in 0..5 {
            assert_eq!(put("guess", cpu).unwrap_err().0, 403);
        }
        assert_eq!(put("open sesame", cpu).unwrap_err().0, 429);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
