//! The remote control app that is installed beside SBHA. It works by itself;
//! SBHA tells it which server to use, switches it on and off, and proves to
//! the central server which number belongs to this computer.

use crate::config::Config;
use crate::password::hex;
use crate::util::{self, log};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

const APP: &str = "SBHA-Remote";

struct App {
    program: PathBuf,
    /// Its folder of settings, as the service uses it.
    settings: PathBuf,
}

impl App {
    fn find() -> Option<App> {
        #[cfg(windows)]
        let (program, settings) = {
            // This program can be a 32-bit one, the app never is.
            let env = |k: &str, d: &str| PathBuf::from(std::env::var_os(k).unwrap_or(d.into()));
            let programs = std::env::var_os("ProgramW6432").map_or_else(|| env("ProgramFiles", "C:\\Program Files"), PathBuf::from);
            (programs.join(APP).join(format!("{APP}.exe")), env("SystemRoot", "C:\\Windows").join("ServiceProfiles\\LocalService\\AppData\\Roaming").join(APP).join("config"))
        };
        #[cfg(target_os = "macos")]
        let (program, settings) = (PathBuf::from(format!("/Applications/{APP}.app/Contents/MacOS/{APP}")), PathBuf::from(format!("/var/root/Library/Preferences/com.carriez.{APP}")));
        #[cfg(all(unix, not(target_os = "macos")))]
        let (program, settings) = (PathBuf::from("/usr/bin").join(APP.to_lowercase()), PathBuf::from("/root/.config").join(APP.to_lowercase()));
        program.is_file().then_some(App { program, settings })
    }

    fn file(&self, suffix: &str) -> Result<toml::Table, String> {
        let path = self.settings.join(format!("{APP}{suffix}.toml"));
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        text.parse().map_err(|_| format!("{} is not readable", path.display()))
    }

    fn ask(&self, args: &[&str]) -> Result<String, String> {
        util::run(Command::new(&self.program).args(args), Duration::from_secs(20))
    }

    fn number(&self) -> Result<String, String> {
        let out = self.ask(&["--get-id"])?;
        // It may write remarks before the answer.
        let id = out.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("").to_string();
        if id.is_empty() || id.len() > 32 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return Err("the remote control app has no number yet".into());
        }
        Ok(id)
    }

    fn key(&self) -> Result<SigningKey, String> {
        key_in(&self.file("")?).ok_or("the remote control app has no key yet".into())
    }
}

fn key_in(t: &toml::Table) -> Option<SigningKey> {
    let bytes: Option<Vec<u8>> = t.get("key_pair")?.get(0)?.as_array()?.iter().map(|b| b.as_integer().and_then(|b| u8::try_from(b).ok())).collect();
    SigningKey::from_keypair_bytes(&bytes?.try_into().ok()?).ok()
}

/// The server knows the public key of each number, so nobody can report the
/// number of another computer. `key` is what this computer is known by there.
fn proof(app: &SigningKey, key: &str, number: &str) -> String {
    let who = hex(&Sha256::digest(key.as_bytes()));
    hex(&app.sign(format!("sbha remote control\n{who}\n{number}").as_bytes()).to_bytes())
}

/// Part of a report. Nothing if the app is not installed or not ready.
pub fn tell(cfg: &Config, key: &str) -> Value {
    let Some(app) = App::find() else { return Value::Null };
    match app.number().and_then(|id| Ok((proof(&app.key()?, key, &id), id))) {
        Ok((proof, id)) => json!({"id": id, "proof": proof, "allowed": cfg.server.allow_remote}),
        Err(_) => Value::Null,
    }
}

/// What the app should be set to. The address comes from the settings of this
/// computer: the answer of the server cannot send the app anywhere else.
fn wanted(cfg: &Config, answer: &Value) -> Vec<(&'static str, String)> {
    let host = crate::kuma::host(&cfg.server.url).unwrap_or_default();
    let key = answer["key"].as_str().unwrap_or("");
    let on = cfg.server.allow_remote && answer["on"] == true;
    if host.is_empty() || key.len() < 40 || key.len() > 60 || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)) {
        return vec![("stop-service", "Y".into())];
    }
    vec![
        ("custom-rendezvous-server", host.clone()),
        ("relay-server", host),
        ("api-server", cfg.server.url.clone()),
        ("key", key.into()),
        // Without permission it keeps no contact at all.
        ("stop-service", if on { "N" } else { "Y" }.into()),
    ]
}

/// After each report: brings the app in line. Only writes what differs.
pub fn follow(cfg: &Config, answer: &Value) {
    let Some(app) = App::find() else { return };
    if answer.is_null() {
        return;
    }
    let now = app.file("2").ok().and_then(|t| t.get("options").and_then(|o| o.as_table().cloned())).unwrap_or_default();
    let mut changed = vec![];
    for (name, value) in wanted(cfg, answer) {
        let is = now.get(name).and_then(|v| v.as_str()).unwrap_or(if name == "stop-service" { "N" } else { "" });
        if is == value {
            continue;
        }
        if let Err(e) = app.ask(&["--option", name, &value]) {
            log(&format!("remote control: {e}"));
            return;
        }
        changed.push(name);
    }
    if !changed.is_empty() {
        log(&format!("remote control: set {}", changed.join(", ")));
    }
}

pub fn installed() -> bool {
    App::find().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_read_and_the_proof_is_the_one_the_server_checks() {
        let k = SigningKey::from_bytes(&[7; 32]);
        let list = |b: &[u8]| b.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(", ");
        let t: toml::Table = format!("enc_id = 'x'\nkey_pair = [\n[{}],\n[{}],\n]\n", list(&k.to_keypair_bytes()), list(k.verifying_key().as_bytes())).parse().unwrap();
        let read = key_in(&t).unwrap();
        assert_eq!(read, k);
        let p = proof(&read, "KEY", "123456789");
        let sig: Vec<u8> = (0..p.len()).step_by(2).map(|i| u8::from_str_radix(&p[i..i + 2], 16).unwrap()).collect();
        let text = format!("sbha remote control\n{}\n123456789", hex(&Sha256::digest(b"KEY")));
        assert!(k.verifying_key().verify_strict(text.as_bytes(), &sig.as_slice().try_into().unwrap()).is_ok());
        for broken in ["", "key_pair = []", "key_pair = [[1, 2], [3]]", "key_pair = [[300], []]", "key_pair = 'x'"] {
            assert!(key_in(&broken.parse().unwrap()).is_none(), "{broken}");
        }
    }

    #[test]
    fn the_server_cannot_redirect_the_app_or_switch_it_on_against_the_owner() {
        let mut cfg = Config::default();
        cfg.server.url = "https://sbha.example.com:8443".into();
        let key = "A".repeat(43) + "=";
        let of = |c: &Config, a: Value| wanted(c, &a).into_iter().collect::<std::collections::BTreeMap<_, _>>();
        let w = of(&cfg, json!({"on": true, "key": key, "server": "evil.example"}));
        assert_eq!((w["custom-rendezvous-server"].as_str(), w["api-server"].as_str(), w["stop-service"].as_str()), ("sbha.example.com", "https://sbha.example.com:8443", "N"));
        assert_eq!(of(&cfg, json!({"on": false, "key": key}))["stop-service"], "Y");
        assert_eq!(of(&cfg, json!({"on": true, "key": "--option"})).len(), 1);
        cfg.server.allow_remote = false;
        assert_eq!(of(&cfg, json!({"on": true, "key": key}))["stop-service"], "Y");
    }
}
