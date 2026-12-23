//! Web Bot Auth: bots that sign their requests.
//!
//! The `Signature-Agent` header names a key directory, but anyone can write anything there.
//! Only directories the owner trusts are ever fetched, so a request can never make this
//! server call a URL of its choosing.

use std::collections::HashMap;

use hyper::HeaderMap;
use sfv::FieldType;
use web_bot_auth::components::{CoveredComponent, DerivedComponent, HTTPField, HTTPFieldParameters};
use web_bot_auth::keyring::{JSONWebKeySet, KeyRing, Thumbprintable};
use web_bot_auth::message_signatures::SignedMessage;
use web_bot_auth::{ImplementationError, SignatureAgentLink, WebBotAuthVerifier};

pub const WELL_KNOWN: &str = "/.well-known/http-message-signatures-directory";

pub struct Signed<'a> {
    pub authority: &'a str,
    pub method: &'a str,
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub headers: &'a HeaderMap,
}

impl SignedMessage for Signed<'_> {
    fn lookup_component(&self, name: &CoveredComponent) -> Vec<String> {
        match name {
            CoveredComponent::Derived(DerivedComponent::Authority { .. }) => vec![self.authority.to_ascii_lowercase()],
            CoveredComponent::Derived(DerivedComponent::Method { .. }) => vec![self.method.to_owned()],
            CoveredComponent::Derived(DerivedComponent::Path { .. }) => vec![self.path.to_owned()],
            CoveredComponent::Derived(DerivedComponent::Query { .. }) => vec![format!("?{}", self.query.unwrap_or_default())],
            CoveredComponent::Derived(DerivedComponent::RequestTarget { .. }) => {
                vec![self.query.map_or_else(|| self.path.to_owned(), |q| format!("{}?{q}", self.path))]
            }
            CoveredComponent::HTTP(HTTPField { name, parameters }) => {
                let values: Vec<String> =
                    self.headers.get_all(name.as_str()).iter().filter_map(|v| v.to_str().ok()).map(|v| v.trim().to_owned()).collect();
                match parameters.0.as_slice() {
                    [] => values,
                    [HTTPFieldParameters::Key(key)] => member(&values.join(", "), key).into_iter().collect(),
                    _ => Vec::new(),
                }
            }
            // A signature over anything else cannot be checked here, so it will not verify.
            CoveredComponent::Derived(_) => Vec::new(),
        }
    }
}

/// One member of a dictionary header, in canonical form.
fn member(header: &str, key: &str) -> Option<String> {
    let dict: sfv::Dictionary = sfv::Parser::new(header).parse().ok()?;
    match dict.get(key)? {
        sfv::ListEntry::Item(i) => Some(i.serialize()),
        sfv::ListEntry::InnerList(l) => vec![sfv::ListEntry::InnerList(l.clone())].serialize(),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing was signed, or it was signed by someone we do not know.
    Unknown,
    /// Signed by the holder of a key in this trusted directory.
    Proven(String),
    /// Claims a trusted directory, uses one of its keys, and the signature is wrong.
    Forged,
}

#[derive(Default)]
pub struct Keys {
    /// Origin (`https://chatgpt.com`) to its keys. Kept apart, so one operator cannot sign for another.
    rings: HashMap<String, KeyRing>,
}

impl Keys {
    pub fn load(&mut self, origin: &str, jwks: &[u8]) -> Result<usize, String> {
        #[derive(serde::Deserialize)]
        struct Loose {
            keys: Vec<serde_json::Value>,
        }
        let loose: Loose = serde_json::from_slice(jwks).map_err(|e| e.to_string())?;
        let keys: Vec<Thumbprintable> = loose.keys.into_iter().filter_map(|k| serde_json::from_value(k).ok()).collect();
        let total = keys.len();
        let mut ring = KeyRing::default();
        let failed = ring.import_jwks(JSONWebKeySet { keys }).iter().flatten().count();
        if total == failed {
            return Err("no usable keys".into());
        }
        self.rings.insert(origin.to_owned(), ring);
        Ok(total - failed)
    }

    pub fn check(&self, m: &Signed) -> Outcome {
        if !m.headers.contains_key("signature-input") {
            return Outcome::Unknown;
        }
        let Ok(v) = WebBotAuthVerifier::parse(m) else { return Outcome::Unknown };
        let Some((origin, ring)) = v.get_signature_agents().iter().find_map(|a| {
            let (SignatureAgentLink::Directory(u) | SignatureAgentLink::LegacyDirectory(u) | SignatureAgentLink::JwksUri(u)) = a else { return None };
            self.rings.get_key_value(&origin_of(u)?)
        }) else {
            return Outcome::Unknown;
        };
        // Keys rotate. One we have not fetched yet proves nothing either way.
        let known = v.get_parsed_label().base.parameters.details.keyid.as_ref().is_some_and(|id| ring.get(id).is_some());
        match v.verify(ring, None) {
            Ok(_) => Outcome::Proven(origin.clone()),
            Err(ImplementationError::WebBotAuth(_)) => Outcome::Unknown,
            Err(_) if known => Outcome::Forged,
            Err(_) => Outcome::Unknown,
        }
    }
}

/// `https://Example.com/x` to `https://example.com`. Anything but https is refused.
pub fn origin_of(url: &str) -> Option<String> {
    let rest = url.get(..8).filter(|s| s.eq_ignore_ascii_case("https://")).map(|_| &url[8..])?;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty() && !host.contains('@')).then(|| format!("https://{}", host.to_ascii_lowercase()))
}

#[cfg(test)]
pub mod testkit {
    use super::*;
    use web_bot_auth::keyring::Algorithm;
    use web_bot_auth::message_signatures::{MessageSigner, UnsignedMessage};

    const SEED: [u8; 32] = [
        0x9f, 0x83, 0x62, 0xf8, 0x7a, 0x48, 0x4a, 0x95, 0x4e, 0x6e, 0x74, 0x0c, 0x5b, 0x4c, 0x0e, 0x84, 0x22, 0x91, 0x39, 0xa2, 0x0a, 0xa8, 0xab,
        0x56, 0xff, 0x66, 0x58, 0x6f, 0x6a, 0x7d, 0x29, 0xc5,
    ];
    /// The Ed25519 test key of RFC 9421, appendix B.1.4.
    pub const JWKS: &str = r#"{"keys":[{"kty":"OKP","crv":"Ed25519","x":"JrQLj5P_89iXES9-vFgrIy29clF9CC_oPPsw3c5D0bs","use":"sig"},{"kty":"new"}]}"#;

    struct Draft {
        authority: String,
        agent: String,
        out: (String, String),
    }

    impl UnsignedMessage for Draft {
        fn fetch_components_to_cover(&self) -> indexmap::IndexMap<CoveredComponent, String> {
            let agent = HTTPField {
                name: "signature-agent".into(),
                parameters: web_bot_auth::components::HTTPFieldParametersSet(vec![HTTPFieldParameters::Key("sig1".into())]),
            };
            [
                (CoveredComponent::Derived(DerivedComponent::Authority { req: false }), self.authority.clone()),
                (CoveredComponent::HTTP(agent), format!("\"{}\"", self.agent)),
            ]
            .into_iter()
            .collect()
        }
        fn register_header_contents(&mut self, input: String, signature: String) {
            self.out = (input, signature);
        }
    }

    /// Headers of a correctly signed request.
    pub fn sign(authority: &str, agent: &str, seconds: u64) -> HeaderMap {
        let mut d = Draft { authority: authority.into(), agent: agent.into(), out: Default::default() };
        let key: Thumbprintable = serde_json::from_value(serde_json::from_str::<serde_json::Value>(JWKS).unwrap()["keys"][0].clone()).unwrap();
        MessageSigner { keyid: key.b64_thumbprint(), nonce: "bm9uY2U".into(), tag: "web-bot-auth".into() }
            .generate_signature_headers_content(&mut d, std::time::Duration::from_secs(seconds), Algorithm::Ed25519, &SEED)
            .unwrap();
        let mut h = HeaderMap::new();
        h.insert("signature-agent", format!("sig1=\"{agent}\"").parse().unwrap());
        h.insert("signature-input", format!("sig1={}", d.out.0).parse().unwrap());
        h.insert("signature", format!("sig1={}", d.out.1).parse().unwrap());
        h
    }
}

#[cfg(test)]
mod tests {
    use super::testkit::{JWKS, sign};
    use super::*;

    const AGENT: &str = "https://bot.example";

    fn keys() -> Keys {
        let mut k = Keys::default();
        assert_eq!(k.load(AGENT, JWKS.as_bytes()), Ok(1), "unknown key types are skipped");
        k
    }

    fn check(authority: &str, h: &HeaderMap) -> Outcome {
        keys().check(&Signed { authority, method: "GET", path: "/x", query: None, headers: h })
    }

    #[test]
    fn a_signed_request_is_proven() {
        assert_eq!(check("site.example", &sign("site.example", AGENT, 60)), Outcome::Proven(AGENT.into()));
        assert_eq!(check("Site.Example", &sign("site.example", AGENT, 60)), Outcome::Proven(AGENT.into()));
    }

    #[test]
    fn a_signature_for_another_site_or_a_changed_one_is_forged() {
        assert_eq!(check("other.example", &sign("site.example", AGENT, 60)), Outcome::Forged);
        let mut h = sign("site.example", AGENT, 60);
        h.insert("signature", format!("sig1=:{}:", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [1u8; 64])).parse().unwrap());
        assert_eq!(check("site.example", &h), Outcome::Forged);
    }

    #[test]
    fn expired_unsigned_and_untrusted_prove_nothing() {
        assert_eq!(check("site.example", &sign("site.example", AGENT, 0)), Outcome::Unknown);
        assert_eq!(check("site.example", &HeaderMap::new()), Outcome::Unknown);
        assert_eq!(check("site.example", &sign("site.example", "https://stranger.example", 60)), Outcome::Unknown);
        let mut h = sign("site.example", AGENT, 60);
        h.insert("signature-input", "junk((".parse().unwrap());
        assert_eq!(check("site.example", &h), Outcome::Unknown);
    }

    #[test]
    fn only_https_origins() {
        assert_eq!(origin_of("https://ChatGPT.com/a/b?c").as_deref(), Some("https://chatgpt.com"));
        for bad in ["http://a.example", "https://", "https://u@evil.example/", "file:///etc/passwd", "", "héttps://x"] {
            assert_eq!(origin_of(bad), None, "{bad}");
        }
    }
}
