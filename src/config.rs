//! Settings. Everything has a default that is safe on an unknown site.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;

use clap::ValueEnum;
use serde::{Deserialize, Serialize};

use crate::bots::Range;
use crate::gate::Limits;
use crate::signature::origin_of;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Let everything through and show what would have happened.
    Observe,
    /// Make requests wait when the site is busy.
    Protect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Collectors {
    /// Crawlers that gather training data share a small part of the origin's time.
    Limit,
    /// They are turned away.
    Block,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub listen: SocketAddr,
    pub upstream: String,
    pub mode: Mode,
    /// `None` turns the dashboard off. In a settings file, write `dashboard = "off"` for that;
    /// `--dashboard off` does the same thing on the command line.
    #[serde(deserialize_with = "deserialize_dashboard")]
    pub dashboard: Option<SocketAddr>,
    pub capacity: f64,
    pub target: f64,
    pub strangers: f64,
    pub collectors_share: f64,
    pub collectors: Collectors,
    pub open: Vec<String>,
    pub trusted_proxies: Vec<String>,
    pub signed_agents: Vec<String>,
    /// Host names this site answers to. Empty accepts any.
    pub hosts: Vec<String>,
    pub fetch_lists: bool,
    pub key_file: Option<std::path::PathBuf>,
    /// Bait at paths nobody honest asks for, confirmed safe before it is ever served.
    pub decoys: bool,
    /// How much of a page your own site marks cacheable to hold in memory. 0 turns caching off.
    pub cache_mb: f64,
    /// Refuses a short list of unambiguous attack patterns: path traversal, a null byte, an
    /// unobfuscated Log4Shell payload, or an automated SQL injection probe.
    pub waf: bool,
}

impl Default for Config {
    fn default() -> Self {
        let l = Limits::default();
        Self {
            listen: ([127, 0, 0, 1], 8080).into(),
            upstream: "http://127.0.0.1:3000".into(),
            mode: Mode::Observe,
            dashboard: Some(([127, 0, 0, 1], 9180).into()),
            capacity: l.capacity,
            target: l.target,
            strangers: l.strangers,
            collectors_share: l.collectors,
            collectors: Collectors::Limit,
            open: Vec::new(),
            trusted_proxies: vec!["127.0.0.0/8".into(), "::1".into()],
            signed_agents: vec!["https://chatgpt.com".into(), "https://agent.bot.goog".into()],
            hosts: Vec::new(),
            fetch_lists: true,
            key_file: None,
            decoys: false,
            cache_mb: 64.0,
            waf: true,
        }
    }
}

/// Accepts `dashboard = "off"` as well as an address, the same two forms `--dashboard` takes on
/// the command line. Plain `Option<SocketAddr>` has no way to spell "off" in TOML: an absent
/// key falls back to `Config::default`'s dashboard, which is on, and TOML itself has no null.
fn deserialize_dashboard<'de, D>(deserializer: D) -> Result<Option<SocketAddr>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Addr(SocketAddr),
        Text(String),
    }
    match Raw::deserialize(deserializer)? {
        Raw::Addr(a) => Ok(Some(a)),
        Raw::Text(s) if s.eq_ignore_ascii_case("off") => Ok(None),
        Raw::Text(s) => Err(serde::de::Error::custom(format!("dashboard: \"{s}\" must be \"off\" or an address like 127.0.0.1:9180"))),
    }
}

/// Always open: a crawler must be able to read the rules, and `git clone` is the polite way to take a copy.
const ALWAYS_OPEN: &[&str] =
    &["/robots.txt", "/favicon.ico", "/.well-known/**", "/**/info/refs", "/**/git-upload-pack", "/**/git-receive-pack", "/**/info/lfs/**"];

impl Config {
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        toml::from_str(&text).map_err(|e| format!("{}: {}", path.display(), e.to_string().trim_end()))
    }

    pub fn check(&self) -> Result<(), String> {
        let up: hyper::Uri = self.upstream.parse().map_err(|_| format!("upstream \"{}\" is not a URL", self.upstream))?;
        if up.scheme_str() != Some("http") || up.authority().is_none() || up.path().len() > 1 || up.query().is_some() {
            return Err(format!("upstream must look like http://127.0.0.1:3000, got \"{}\"", self.upstream));
        }
        if !(self.capacity.is_finite() && self.capacity > 0.0) {
            return Err("capacity must be more than 0".into());
        }
        if !(self.cache_mb.is_finite() && self.cache_mb >= 0.0) {
            return Err("cache_mb must be 0 or more".into());
        }
        for (name, v) in [("target", self.target), ("strangers", self.strangers), ("collectors_share", self.collectors_share)] {
            if !(v > 0.0 && v <= 1.0) {
                return Err(format!("{name} must be more than 0 and at most 1, got {v}"));
            }
        }
        for r in &self.trusted_proxies {
            Range::parse(r).ok_or_else(|| format!("trusted_proxies: \"{r}\" is not an address or range"))?;
        }
        for a in &self.signed_agents {
            origin_of(a).ok_or_else(|| format!("signed_agents: \"{a}\" must start with https://"))?;
        }
        for p in &self.open {
            if !p.starts_with('/') {
                return Err(format!("open: \"{p}\" must start with /"));
            }
        }
        if self.dashboard == Some(self.listen) {
            return Err("listen and dashboard cannot share an address".into());
        }
        Ok(())
    }

    pub fn limits(&self) -> Limits {
        Limits { capacity: self.capacity, target: self.target, strangers: self.strangers, collectors: self.collectors_share }
    }

    pub fn is_open(&self, path: &str) -> bool {
        ALWAYS_OPEN.iter().copied().chain(self.open.iter().map(String::as_str)).any(|p| matches(p, path))
    }
}

/// Who may tell us the visitor's real address.
pub struct Trusted(Vec<Range>);

impl Trusted {
    pub fn new(list: &[String]) -> Self {
        Self(list.iter().filter_map(|r| Range::parse(r)).collect())
    }

    pub fn has(&self, ip: IpAddr) -> bool {
        self.0.iter().any(|r| r.contains(ip))
    }

    /// The address nearest to us that is not one of our own proxies. Anything further left
    /// in the header was written by the visitor.
    pub fn visitor(&self, peer: IpAddr, forwarded: &str) -> IpAddr {
        if !self.has(peer) {
            return peer;
        }
        let mut last = peer;
        for part in forwarded.rsplit(',') {
            let part = part.trim().trim_matches('"');
            let Some(ip) = part.parse::<IpAddr>().ok().or_else(|| part.parse::<SocketAddr>().ok().map(|a| a.ip())) else { break };
            last = ip.to_canonical();
            if !self.has(last) {
                break;
            }
        }
        last
    }
}

/// `*` stands for part of one segment, `**` for any number of segments.
pub fn matches(pattern: &str, path: &str) -> bool {
    fn segments(p: &[&str], s: &[&str]) -> bool {
        match p.split_first() {
            None => s.is_empty(),
            Some((&"**", rest)) => (0..=s.len()).any(|i| segments(rest, &s[i..])),
            Some((first, rest)) => s.split_first().is_some_and(|(seg, more)| one(first, seg) && segments(rest, more)),
        }
    }
    fn one(p: &str, s: &str) -> bool {
        match p.split_once('*') {
            None => p == s,
            Some((head, tail)) => s.strip_prefix(head).is_some_and(|s| (0..=s.len()).any(|i| s.is_char_boundary(i) && one(tail, &s[i..]))),
        }
    }
    let split = |s: &'_ str| -> Vec<String> { s.trim_matches('/').split('/').filter(|x| !x.is_empty()).map(String::from).collect() };
    let (p, s) = (split(pattern), split(path));
    if s.len() > 64 {
        return false;
    }
    segments(&p.iter().map(String::as_str).collect::<Vec<_>>(), &s.iter().map(String::as_str).collect::<Vec<_>>())
}

/// Written by `wicketgate init`.
pub const EXAMPLE: &str = include_str!("../wicketgate.example.toml");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_file_is_the_default() {
        let c: Config = toml::from_str(EXAMPLE).unwrap();
        c.check().unwrap();
        assert_eq!(format!("{c:?}"), format!("{:?}", Config::default()));
        // Every setting is mentioned, so the file is also the reference.
        for key in ["key_file", "hosts", "open"] {
            assert!(EXAMPLE.contains(key), "{key}");
        }
    }

    #[test]
    fn mistakes_are_explained() {
        for (toml, expect) in [
            ("upstream = \"https://x\"", "must look like"),
            ("upstream = \"localhost:3000\"", "must look like"),
            ("capacity = 0", "capacity"),
            ("strangers = 1.5", "strangers"),
            ("trusted_proxies = [\"proxy\"]", "trusted_proxies"),
            ("signed_agents = [\"http://a.example\"]", "https://"),
            ("open = [\"feed\"]", "start with /"),
            ("dashboard = \"127.0.0.1:8080\"", "share"),
        ] {
            let c: Config = toml::from_str(toml).unwrap();
            let e = c.check().unwrap_err();
            assert!(e.contains(expect), "{toml}: {e}");
        }
        assert!(toml::from_str::<Config>("capactiy = 3").is_err(), "a misspelt setting is an error");
    }

    #[test]
    fn dashboard_off_in_a_settings_file_means_none() {
        let c: Config = toml::from_str("dashboard = \"off\"").unwrap();
        assert_eq!(c.dashboard, None);
        let c: Config = toml::from_str("dashboard = \"OFF\"").unwrap();
        assert_eq!(c.dashboard, None, "case-insensitive, matching --dashboard off");
        let e = toml::from_str::<Config>("dashboard = \"sideways\"").unwrap_err().to_string();
        assert!(e.contains("off") && e.contains("127.0.0.1:9180"), "{e}");
    }

    #[test]
    fn patterns() {
        for (p, path, yes) in [
            ("/**/info/refs", "/owner/repo.git/info/refs", true),
            ("/**/info/refs", "/info/refs", true),
            ("/**/info/refs", "/owner/repo/info/refs/x", false),
            ("/*.rss", "/news.rss", true),
            ("/*.rss", "/a/news.rss", false),
            ("/api/**", "/api", true),
            ("/api/**", "/apis/x", false),
            ("/a*b*c", "/aXXbYYc", true),
            ("/a*b*c", "/aXXc", false),
            ("/é*", "/éa", true),
        ] {
            assert_eq!(matches(p, path), yes, "{p} {path}");
        }
        let c = Config::default();
        assert!(c.is_open("/robots.txt") && !c.is_open("/owner/repo/archive/main.zip"));
    }

    #[test]
    fn a_visitor_cannot_choose_their_address() {
        let t = Trusted::new(&["10.0.0.0/8".into()]);
        let (proxy, outside) = ("10.0.0.2".parse().unwrap(), "203.0.113.5".parse::<IpAddr>().unwrap());
        assert_eq!(t.visitor(outside, "1.1.1.1"), outside, "header from a stranger is ignored");
        assert_eq!(t.visitor(proxy, "1.1.1.1, 203.0.113.5"), outside, "only the part our proxy added counts");
        assert_eq!(t.visitor(proxy, "203.0.113.5, 10.0.0.9"), outside, "two of our proxies in a row");
        assert_eq!(t.visitor(proxy, "203.0.113.5:4711"), outside);
        assert_eq!(t.visitor(proxy, ""), proxy);
        assert_eq!(t.visitor(proxy, "garbage"), proxy);
    }
}
