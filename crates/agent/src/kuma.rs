//! Uptime Kuma push: URL handling, secret masking and the HTTP client.

use std::time::Duration;

const MARK: &str = "/api/push/";

/// Accepts what people copy from Kuma (with "?status=up&msg=OK&ping=") and
/// keeps only the part that matters.
pub fn normalise_url(text: &str) -> Result<String, String> {
    let url = text.trim().split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    let bad = || "the Kuma push URL must look like https://your-kuma-server/api/push/XXXXXXXX".to_string();
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(bad());
    }
    let (host, token) = url.split_once(MARK).ok_or_else(bad)?;
    if host.split("://").nth(1).unwrap_or("").is_empty() || token.is_empty() || token.contains('/') {
        return Err(bad());
    }
    Ok(url.to_string())
}

/// Hide every push token in a text, wherever it appears.
pub fn mask(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(MARK) {
        let after = &rest[i + MARK.len()..];
        let end = after.find(|c: char| !(c.is_ascii_alphanumeric() || "-_%.~".contains(c))).unwrap_or(after.len());
        out.push_str(&rest[..i + MARK.len()]);
        out.push_str("********");
        rest = &after[end..];
    }
    out + rest
}

pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char)
        } else {
            out.push_str(&format!("%{b:02X}"))
        }
    }
    out
}

/// Kuma's `ping` field is left out on purpose: it is a response time, not a
/// place for health data.
pub fn push_url(base: &str, up: bool, msg: &str) -> String {
    format!("{base}?status={}&msg={}", if up { "up" } else { "down" }, encode(msg))
}

pub fn host(url: &str) -> Option<String> {
    let rest = url.split("://").nth(1)?.split('/').next()?;
    let rest = rest.rsplit('@').next()?;
    let h = if let Some(v6) = rest.strip_prefix('[') { v6.split(']').next()? } else { rest.split(':').next()? };
    (!h.is_empty()).then(|| h.to_string())
}

pub struct Reply {
    pub status: u16,
    /// Server clock minus our clock, in seconds.
    pub drift: Option<f64>,
    pub body: String,
}

pub fn agent(timeout: Duration) -> Result<ureq::Agent, String> {
    let b = ureq::AgentBuilder::new().timeout(timeout).redirects(0).user_agent(concat!("SBHA/", env!("CARGO_PKG_VERSION")));
    #[cfg(windows)]
    let b = b.tls_connector(std::sync::Arc::new(native_tls::TlsConnector::new().map_err(|e| e.to_string())?));
    Ok(b.build())
}

/// How far this computer's clock is behind the server's.
pub fn drift(resp: &ureq::Response, begin: std::time::SystemTime, end: std::time::SystemTime) -> Option<f64> {
    let server = httpdate::parse_http_date(resp.header("date")?).ok()?;
    let secs = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    // The header has whole seconds, so on average it is half a second old.
    Some(secs(server) + 0.5 - (secs(begin) + secs(end)) / 2.0)
}

pub fn get(url: &str, timeout: Duration) -> Result<Reply, String> {
    let begin = std::time::SystemTime::now();
    let resp = match agent(timeout)?.get(url).call() {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => return Err(mask(&e.to_string())),
    };
    let end = std::time::SystemTime::now();
    let drift = drift(&resp, begin, end);
    let status = resp.status();
    let mut body = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::Read::take(resp.into_reader(), 4096), &mut body);
    Ok(Reply { status, drift, body })
}

/// Returns the clock drift when Kuma accepted the heartbeat.
pub fn push(base: &str, up: bool, msg: &str) -> Result<Option<f64>, String> {
    let r = get(&push_url(base, up, msg), Duration::from_secs(20))?;
    let j: serde_json::Value = serde_json::from_str(&r.body).unwrap_or_default();
    if r.status == 200 && j["ok"] == true {
        return Ok(r.drift);
    }
    Err(match j["msg"].as_str() {
        Some(m) => format!("Kuma refused the heartbeat: {} (HTTP {})", mask(&crate::util::cut(m, 150)), r.status),
        None => format!("the server answered HTTP {} but not like Uptime Kuma; check the push URL", r.status),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_pasted_urls() {
        let ok = "https://kuma.example.com/api/push/abC123";
        assert_eq!(normalise_url(" https://kuma.example.com/api/push/abC123?status=up&msg=OK&ping= ").unwrap(), ok);
        assert_eq!(normalise_url("http://10.0.0.5:3001/api/push/x/").unwrap(), "http://10.0.0.5:3001/api/push/x");
        for bad in ["", "kuma.example.com/api/push/x", "https://kuma/dashboard", "https:///api/push/x", "https://k/api/push/", "ftp://k/api/push/x"] {
            assert!(normalise_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn masks_tokens_everywhere() {
        let m = mask("a https://k/api/push/S3cret-x?status=up b http://j/api/push/Other: refused");
        assert_eq!(m, "a https://k/api/push/********?status=up b http://j/api/push/********: refused");
        assert_eq!(mask("nothing"), "nothing");
    }

    #[test]
    fn builds_push_urls_without_ping() {
        let u = push_url("https://k/api/push/t", false, "DOWN: disk 46% | C:");
        assert_eq!(u, "https://k/api/push/t?status=down&msg=DOWN%3A%20disk%2046%25%20%7C%20C%3A");
        assert!(!u.contains("ping"));
    }

    #[test]
    fn finds_hosts() {
        assert_eq!(host("https://k.example:3001/api").as_deref(), Some("k.example"));
        assert_eq!(host("http://[::1]:80/").as_deref(), Some("::1"));
    }
}
