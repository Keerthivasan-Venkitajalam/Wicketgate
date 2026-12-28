//! Signed cookies: a *ticket* says how long someone has waited, a *pass* says they have
//! been here before. The server stores neither.
//!
//! Both are tied to the browser and to the neighbourhood of the address (/24 or /48), so
//! one pass cannot be handed to a swarm.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::net::IpAddr;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

pub const COOKIE: &str = "wicket";
/// How long a pass is good for.
pub const PASS_DAYS: u64 = 7;
pub(crate) const TICKET_S: u64 = 15 * 60;
const MAC_LEN: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Was told to wait.
    Ticket,
    /// Was let in.
    Pass,
}

/// What a cookie says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    /// A random number that stands for the visitor.
    pub id: u64,
    /// Unix seconds.
    pub issued: u64,
}

/// Makes the cookies and tells genuine ones from others.
pub struct Signer {
    key: [u8; 32],
}

impl Signer {
    pub fn new(key: [u8; 32]) -> Self {
        Self { key }
    }

    /// For hosts whose key is a secret of any length.
    pub fn from_secret(secret: &[u8]) -> Self {
        Self::new(Sha256::digest(secret).into())
    }

    fn mac(&self, body: &[u8], ip: IpAddr, user_agent: &str) -> Hmac<Sha256> {
        let mut m = Hmac::<Sha256>::new_from_slice(&self.key).expect("any key length works");
        m.update(body);
        m.update(&neighbourhood(ip));
        m.update(&Sha256::digest(user_agent.as_bytes()));
        m
    }

    /// The cookie's value.
    pub fn seal(&self, t: Token, ip: IpAddr, user_agent: &str) -> String {
        let mut body = Vec::with_capacity(17 + MAC_LEN);
        body.push(match t.kind {
            Kind::Ticket => 1,
            Kind::Pass => 2,
        });
        body.extend_from_slice(&t.id.to_be_bytes());
        body.extend_from_slice(&t.issued.to_be_bytes());
        let mac = self.mac(&body, ip, user_agent).finalize().into_bytes();
        body.extend_from_slice(&mac[..MAC_LEN]);
        URL_SAFE_NO_PAD.encode(body)
    }

    /// The token, if it is genuine, belongs to this visitor and has not expired.
    pub fn open(&self, value: &str, ip: IpAddr, user_agent: &str, now: u64) -> Option<Token> {
        let raw = URL_SAFE_NO_PAD.decode(value).ok()?;
        if raw.len() != 17 + MAC_LEN {
            return None;
        }
        let (body, mac) = raw.split_at(17);
        self.mac(body, ip, user_agent).verify_truncated_left(mac).ok()?;
        let kind = match body[0] {
            1 => Kind::Ticket,
            2 => Kind::Pass,
            _ => return None,
        };
        let id = u64::from_be_bytes(body[1..9].try_into().ok()?);
        let issued = u64::from_be_bytes(body[9..17].try_into().ok()?);
        let life = if kind == Kind::Pass { PASS_DAYS * 86_400 } else { TICKET_S };
        (issued <= now + 5 && now < issued + life).then_some(Token { kind, id, issued })
    }
}

fn neighbourhood(ip: IpAddr) -> [u8; 7] {
    let mut out = [0; 7];
    match ip.to_canonical() {
        IpAddr::V4(a) => out[1..4].copy_from_slice(&a.octets()[..3]),
        IpAddr::V6(a) => {
            out[0] = 6;
            out[1..7].copy_from_slice(&a.octets()[..6]);
        }
    }
    out
}

/// Finds our cookie, and returns the header without it so the site never sees it.
pub fn split_cookies(header: &str) -> (Option<&str>, String) {
    let mut ours = None;
    let mut rest = Vec::new();
    for part in header.split(';') {
        let part = part.trim();
        match part.split_once('=') {
            Some((name, value)) if name == COOKIE => ours = Some(value),
            _ if part.is_empty() => {}
            _ => rest.push(part),
        }
    }
    (ours, rest.join("; "))
}

/// The `Set-Cookie` header.
pub fn set_cookie(value: &str, max_age: u64, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{COOKIE}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn signer() -> Signer {
        Signer::new([7; 32])
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn a_pass_comes_back_as_it_was_sealed() {
        let t = Token { kind: Kind::Pass, id: 42, issued: NOW };
        let v = signer().seal(t, ip("198.51.100.7"), "Firefox");
        assert_eq!(signer().open(&v, ip("198.51.100.7"), "Firefox", NOW + 60), Some(t));
        assert_eq!(signer().open(&v, ip("198.51.100.200"), "Firefox", NOW + 60), Some(t), "same neighbourhood");
        assert_eq!(signer().open(&v, ip("::ffff:198.51.100.7"), "Firefox", NOW + 60), Some(t), "same address, other notation");
    }

    #[test]
    fn a_pass_cannot_be_shared_altered_or_forged() {
        let v = signer().seal(Token { kind: Kind::Pass, id: 42, issued: NOW }, ip("198.51.100.7"), "Firefox");
        assert_eq!(signer().open(&v, ip("203.0.113.7"), "Firefox", NOW), None, "other network");
        assert_eq!(signer().open(&v, ip("198.51.100.7"), "Chrome", NOW), None, "other browser");
        assert_eq!(Signer::new([8; 32]).open(&v, ip("198.51.100.7"), "Firefox", NOW), None, "other key");
        let raw = URL_SAFE_NO_PAD.decode(&v).unwrap();
        for i in 0..raw.len() {
            let mut bad = raw.clone();
            bad[i] ^= 1;
            assert_eq!(signer().open(&URL_SAFE_NO_PAD.encode(bad), ip("198.51.100.7"), "Firefox", NOW), None, "byte {i}");
        }
        for junk in ["", "a", "====", &v[..v.len() - 4]] {
            assert_eq!(signer().open(junk, ip("198.51.100.7"), "Firefox", NOW), None);
        }
    }

    #[test]
    fn tokens_expire_and_cannot_come_from_the_future() {
        let (a, ua) = (ip("2001:db8:1:2::3"), "Safari");
        let pass = signer().seal(Token { kind: Kind::Pass, id: 1, issued: NOW }, a, ua);
        let ticket = signer().seal(Token { kind: Kind::Ticket, id: 1, issued: NOW }, a, ua);
        assert!(signer().open(&pass, a, ua, NOW + 6 * 86_400).is_some());
        assert!(signer().open(&pass, a, ua, NOW + 8 * 86_400).is_none());
        assert!(signer().open(&ticket, a, ua, NOW + 16 * 60).is_none());
        assert!(signer().open(&pass, a, ua, NOW - 60).is_none());
        assert!(signer().open(&pass, ip("2001:db8:1:ffff::1"), ua, NOW).is_some(), "same /48");
        assert!(signer().open(&pass, ip("2001:db8:2::1"), ua, NOW).is_none());
    }

    #[test]
    fn our_cookie_is_taken_out_and_the_rest_kept() {
        assert_eq!(split_cookies("a=1; wicket=xyz; b=2=3"), (Some("xyz"), "a=1; b=2=3".into()));
        assert_eq!(split_cookies("wicket=xyz"), (Some("xyz"), String::new()));
        assert_eq!(split_cookies("notwicket=1; flag"), (None, "notwicket=1; flag".into()));
    }
}
