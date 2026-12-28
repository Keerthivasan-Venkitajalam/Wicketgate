//! Paths that never wait.

use alloc::string::String;
use alloc::vec::Vec;

/// Always open: a crawler must be able to read the rules, and `git clone` is the polite way to take a copy.
pub const ALWAYS: &[&str] =
    &["/robots.txt", "/favicon.ico", "/.well-known/**", "/**/info/refs", "/**/git-upload-pack", "/**/git-receive-pack", "/**/info/lfs/**"];

/// Whether `path` never waits, by the list above or by the owner's own patterns.
pub fn is_open(path: &str, own: &[String]) -> bool {
    ALWAYS.iter().copied().chain(own.iter().map(String::as_str)).any(|p| matches(p, path))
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
    fn parts(s: &str) -> Vec<&str> {
        s.split('/').filter(|x| !x.is_empty()).collect()
    }
    let (p, s) = (parts(pattern), parts(path));
    s.len() <= 64 && segments(&p, &s)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(is_open("/robots.txt", &[]) && !is_open("/owner/repo/archive/main.zip", &[]));
        assert!(is_open("/feed.xml", &["/feed.xml".into()]));
    }
}
