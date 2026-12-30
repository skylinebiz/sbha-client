//! The web page password: only a salted, deliberately slow hash is stored.

use pbkdf2::pbkdf2_hmac;
use sha2::Sha256;
use std::time::{Duration, Instant};

pub const MIN: usize = 8;
const NAME: &str = "pbkdf2-sha256";
const ROUNDS: u32 = if cfg!(test) { 1000 } else { 600_000 };
const TRIES: u32 = 5;
const PAUSE: Duration = Duration::from_secs(60);

pub fn hex(b: &[u8]) -> String {
    b.iter().fold(String::new(), |s, x| s + &format!("{x:02x}"))
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

fn derive(password: &str, salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut out = [0; 32];
    pbkdf2_hmac::<Sha256>(password.trim().as_bytes(), salt, rounds, &mut out);
    out
}

/// Text for config.toml.
pub fn create(password: &str) -> Result<String, String> {
    if password.trim().chars().count() < MIN {
        return Err(format!("the web page password needs at least {MIN} characters"));
    }
    let mut salt = [0; 16];
    getrandom::getrandom(&mut salt).map_err(|e| format!("no random numbers available: {e}"))?;
    Ok(format!("{NAME}${ROUNDS}${}${}", hex(&salt), hex(&derive(password, &salt, ROUNDS))))
}

fn split(stored: &str) -> Option<(u32, Vec<u8>, Vec<u8>)> {
    let p: Vec<&str> = stored.split('$').collect();
    let [NAME, rounds, salt, hash] = p[..] else { return None };
    let (rounds, salt, hash) = (rounds.parse().ok()?, unhex(salt)?, unhex(hash)?);
    ((1000..=10_000_000).contains(&rounds) && salt.len() >= 16 && hash.len() == 32).then_some((rounds, salt, hash))
}

pub fn valid(stored: &str) -> bool {
    split(stored).is_some()
}

pub fn matches(password: &str, stored: &str) -> bool {
    split(stored).is_some_and(|(rounds, salt, hash)| same(&derive(password, &salt, rounds), &hash))
}

/// Takes equally long wherever the difference is.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |x, (a, b)| x | (a ^ b)) == 0
}

/// Slows down guessing: after some wrong passwords nothing is accepted for a while.
#[derive(Default)]
pub struct Guard {
    wrong: u32,
    until: Option<Instant>,
}

#[derive(Debug, PartialEq)]
pub enum Refused {
    Wrong,
    /// Too many tries; the number of seconds to wait.
    Wait(u64),
}

impl Guard {
    pub const fn new() -> Guard {
        Guard { wrong: 0, until: None }
    }

    pub fn check(&mut self, password: &str, stored: &str, now: Instant) -> Result<(), Refused> {
        if let Some(left) = self.until.and_then(|u| u.checked_duration_since(now)).filter(|d| !d.is_zero()) {
            return Err(Refused::Wait(left.as_secs() + 1));
        }
        self.until = None;
        if matches(password, stored) {
            self.wrong = 0;
            return Ok(());
        }
        self.wrong += 1;
        if self.wrong >= TRIES {
            self.wrong = 0;
            self.until = Some(now + PAUSE);
            crate::util::log("web page: too many wrong passwords, changes are blocked for a minute");
        }
        Err(Refused::Wrong)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_pbkdf2_result() {
        // Published PBKDF2-HMAC-SHA256 test vector (password / salt / 4096).
        assert_eq!(hex(&derive("password", b"salt", 4096)), "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a");
    }

    #[test]
    fn stores_a_salted_hash_only() {
        let (a, b) = (create("Jaipur Störe 1").unwrap(), create("Jaipur Störe 1").unwrap());
        assert!(a != b && valid(&a) && !a.contains("Jaipur"));
        assert!(matches("Jaipur Störe 1", &a) && matches("Jaipur Störe 1", &b));
        assert!(!matches("jaipur störe 1", &a) && !matches("", &a));
        assert!(create("short").is_err() && create("       x       ").is_err());
        for bad in ["", "plain text", "pbkdf2-sha256$1$00$00", "pbkdf2-sha256$600000$zz$zz"] {
            assert!(!valid(bad) && !matches("", bad), "{bad}");
        }
    }

    #[test]
    fn guessing_is_slowed_down() {
        let stored = create("correct horse").unwrap();
        let (mut g, t) = (Guard::new(), Instant::now());
        for _ in 0..TRIES {
            assert_eq!(g.check("wrong", &stored, t), Err(Refused::Wrong));
        }
        assert!(matches!(g.check("correct horse", &stored, t), Err(Refused::Wait(60 | 61))));
        assert_eq!(g.check("correct horse", &stored, t + PAUSE), Ok(()));
    }
}
