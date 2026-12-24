//! The registry: what apps exist, where their data lives, and what can push to them.
//!
//! Persisted as one small TOML file. There is no database: a handful of self-hosted apps is a
//! handful of records, not a workload that needs one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// A name safe to use as a directory component and a URL path segment: letters, digits and
/// hyphens only, and not `.` or `..`. Rejecting anything else here is what keeps an app's own
/// name from ever being read as a path to walk out of its data directory with.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 63 && name != "." && name != ".." && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[derive(Clone, Serialize, Deserialize)]
pub struct App {
    /// The public hostname this app answers to.
    pub host: String,
    /// SHA-256 of the push token. The token itself is shown once, at creation, and never stored.
    pub token_hash: [u8; 32],
    /// Where Wicketgate listens for this app; point your own TLS proxy at it.
    pub port: u16,
    /// The last commit built and served, if any.
    pub deployed: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Registry {
    apps: HashMap<String, App>,
}

impl Registry {
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(s) => toml::from_str(&s).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    pub fn get(&self, name: &str) -> Option<&App> {
        self.apps.get(name)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut App> {
        self.apps.get_mut(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.apps.keys().map(String::as_str)
    }

    pub fn insert(&mut self, name: String, app: App) {
        self.apps.insert(name, app);
    }

    pub fn remove(&mut self, name: &str) -> Option<App> {
        self.apps.remove(name)
    }

    /// The lowest port at or above `from` that no app is already using.
    pub fn free_port(&self, from: u16) -> u16 {
        let used: std::collections::HashSet<u16> = self.apps.values().map(|a| a.port).collect();
        (from..).find(|p| !used.contains(p)).expect("the port range is not exhausted")
    }
}

pub fn hash_token(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// Whether `token` hashes to `expected`, compared without leaking which byte differed first.
pub fn verify_token(token: &str, expected: &[u8; 32]) -> bool {
    let got = hash_token(token);
    got.iter().zip(expected).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

/// A push token: printed once, never stored.
pub fn mint_token() -> String {
    let mut raw = [0u8; 24];
    getrandom::fill(&mut raw).expect("the system provides randomness");
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

pub fn app_dir(data_dir: &Path, name: &str) -> PathBuf {
    data_dir.join("apps").join(name)
}

pub fn registry_path(data_dir: &Path) -> PathBuf {
    data_dir.join("apps.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_walk_out_of_the_data_directory() {
        for ok in ["my-app", "a", "a1-b2"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", "..", ".", "a/b", "a..b", "../../etc", "a.b", "a b", "a/../b"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_token_verifies_only_against_its_own_hash() {
        let t = mint_token();
        let h = hash_token(&t);
        assert!(verify_token(&t, &h));
        assert!(!verify_token("wrong", &h));
        assert!(!verify_token(&mint_token(), &h));
    }

    #[test]
    fn the_registry_survives_a_save_and_load() {
        let dir = std::env::temp_dir().join(format!("courier-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = registry_path(&dir);
        let mut r = Registry::default();
        r.insert("site".into(), App { host: "site.example".into(), token_hash: hash_token("x"), port: 9001, deployed: None });
        r.save(&path).unwrap();
        let back = Registry::load(&path).unwrap();
        assert_eq!(back.get("site").unwrap().port, 9001);
        assert_eq!(back.free_port(9000), 9000, "9000 itself is not taken");
        assert_eq!(back.free_port(9001), 9002, "9001 is taken, so the next one is given");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
