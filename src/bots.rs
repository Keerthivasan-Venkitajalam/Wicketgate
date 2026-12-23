//! Bots that say who they are, and how to check it.
//!
//! Names are matched against the user agent, then proven against the address ranges the
//! operator publishes. A name that fails the check is an impostor; a name whose operator
//! publishes nothing stays unproven.

use std::collections::HashMap;
use std::net::IpAddr;

use serde::Deserialize;

use crate::gate::Lane;

#[derive(Debug, PartialEq, Eq)]
pub struct Bot {
    pub name: &'static str,
    /// Lower-case fragments of the user agent.
    tokens: &'static [&'static str],
    lane: Lane,
    /// Where the operator publishes its addresses.
    feeds: &'static [&'static str],
}

const GOOGLE: &[&str] = &[
    "https://developers.google.com/crawling/ipranges/common-crawlers.json",
    "https://developers.google.com/crawling/ipranges/special-crawlers.json",
    "https://developers.google.com/crawling/ipranges/user-triggered-fetchers-google.json",
];
const ANTHROPIC: &[&str] = &["https://claude.com/crawling/bots.json"];

/// Checked in order, so the specific names come before the general ones.
pub const BOTS: &[Bot] = &[
    Bot { name: "Googlebot", tokens: &["googlebot", "google-inspectiontool", "storebot-google", "adsbot-google"], lane: Lane::Search, feeds: GOOGLE },
    Bot { name: "GoogleOther", tokens: &["googleother", "google-cloudvertexbot"], lane: Lane::Collector, feeds: GOOGLE },
    Bot { name: "Bingbot", tokens: &["bingbot"], lane: Lane::Search, feeds: &["https://www.bing.com/toolbox/bingbot.json"] },
    Bot { name: "DuckDuckBot", tokens: &["duckduckbot", "duckassistbot"], lane: Lane::Search, feeds: &["https://duckduckgo.com/duckduckbot.json"] },
    Bot { name: "Applebot", tokens: &["applebot"], lane: Lane::Search, feeds: &["https://search.developer.apple.com/applebot.json"] },
    Bot { name: "OAI-SearchBot", tokens: &["oai-searchbot"], lane: Lane::Search, feeds: &["https://openai.com/searchbot.json"] },
    Bot { name: "ChatGPT-User", tokens: &["chatgpt-user"], lane: Lane::Assistant, feeds: &["https://openai.com/chatgpt-user.json"] },
    Bot { name: "GPTBot", tokens: &["gptbot"], lane: Lane::Collector, feeds: &["https://openai.com/gptbot.json"] },
    Bot { name: "Claude-User", tokens: &["claude-user"], lane: Lane::Assistant, feeds: ANTHROPIC },
    Bot { name: "Claude-SearchBot", tokens: &["claude-searchbot"], lane: Lane::Search, feeds: ANTHROPIC },
    Bot { name: "ClaudeBot", tokens: &["claudebot"], lane: Lane::Collector, feeds: ANTHROPIC },
    Bot { name: "Perplexity-User", tokens: &["perplexity-user"], lane: Lane::Assistant, feeds: &["https://www.perplexity.ai/perplexity-user.json"] },
    Bot { name: "PerplexityBot", tokens: &["perplexitybot"], lane: Lane::Search, feeds: &["https://www.perplexity.ai/perplexitybot.json"] },
    Bot { name: "MistralAI-User", tokens: &["mistralai-user"], lane: Lane::Assistant, feeds: &["https://mistral.ai/mistralai-user-ips.json"] },
    Bot { name: "CCBot", tokens: &["ccbot"], lane: Lane::Collector, feeds: &["https://index.commoncrawl.org/ccbot.json"] },
    Bot { name: "Meta", tokens: &["meta-externalagent", "meta-externalfetcher", "facebookbot"], lane: Lane::Collector, feeds: &[] },
    Bot { name: "Bytespider", tokens: &["bytespider", "tiktokspider"], lane: Lane::Collector, feeds: &[] },
    Bot { name: "Amazonbot", tokens: &["amazonbot"], lane: Lane::Collector, feeds: &[] },
    Bot { name: "PetalBot", tokens: &["petalbot"], lane: Lane::Collector, feeds: &[] },
    Bot { name: "YandexBot", tokens: &["yandexbot"], lane: Lane::Collector, feeds: &[] },
    Bot { name: "SemrushBot", tokens: &["semrushbot"], lane: Lane::Collector, feeds: &[] },
    Bot { name: "AhrefsBot", tokens: &["ahrefsbot"], lane: Lane::Collector, feeds: &[] },
    // Anything else that calls itself a crawler, after every name above.
    Bot { name: "Other bot", tokens: &["crawler", "spider", "scrapy", "bot/", "bot;", "bot)"], lane: Lane::Collector, feeds: &[] },
];

/// The bot a user agent claims to be.
pub fn claimed(user_agent: &str) -> Option<&'static Bot> {
    let ua = user_agent.to_ascii_lowercase();
    BOTS.iter().find(|b| b.tokens.iter().any(|t| ua.contains(t)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    net: u128,
    bits: u8,
    v4: bool,
}

impl Range {
    pub fn parse(s: &str) -> Option<Self> {
        let (addr, bits) = match s.trim().split_once('/') {
            Some((a, b)) => (a.parse::<IpAddr>().ok()?, Some(b.parse::<u8>().ok()?)),
            None => (s.trim().parse::<IpAddr>().ok()?, None),
        };
        let (value, width, v4) = as_number(addr);
        let bits = bits.unwrap_or(width);
        (bits <= width).then(|| Self { net: prefix(value, bits, width), bits, v4 })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let (value, width, v4) = as_number(ip);
        v4 == self.v4 && prefix(value, self.bits, width) == self.net
    }
}

/// An IPv4 address written as IPv6 is the same visitor.
fn as_number(ip: IpAddr) -> (u128, u8, bool) {
    match ip.to_canonical() {
        IpAddr::V4(a) => (u128::from(u32::from(a)), 32, true),
        IpAddr::V6(a) => (u128::from(a), 128, false),
    }
}

fn prefix(value: u128, bits: u8, width: u8) -> u128 {
    if bits == 0 { 0 } else { value >> (width - bits) }
}

/// Published address lists, by the URL they came from.
#[derive(Default)]
pub struct Directory {
    ranges: HashMap<String, Vec<Range>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Proof {
    Proven,
    /// The operator publishes nothing, or its list could not be fetched.
    Unproven,
    Impostor,
}

impl Directory {
    /// Every list worth fetching.
    pub fn feeds() -> Vec<&'static str> {
        let mut all: Vec<_> = BOTS.iter().flat_map(|b| b.feeds.iter().copied()).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Takes a list in the format Google introduced and everyone else copied.
    pub fn load(&mut self, feed: &str, json: &[u8]) -> Result<usize, String> {
        #[derive(Deserialize)]
        struct Feed {
            prefixes: Vec<Prefix>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Prefix {
            ipv4_prefix: Option<String>,
            ipv6_prefix: Option<String>,
        }
        let feed_json: Feed = serde_json::from_slice(json).map_err(|e| e.to_string())?;
        let ranges: Vec<Range> =
            feed_json.prefixes.iter().filter_map(|p| Range::parse(p.ipv4_prefix.as_deref().or(p.ipv6_prefix.as_deref())?)).collect();
        // An empty or absurd list must never turn a real crawler into an impostor, or everyone into one.
        if ranges.is_empty() || ranges.iter().any(|r| r.bits < 8) {
            return Err("no usable address ranges".into());
        }
        let n = ranges.len();
        self.ranges.insert(feed.to_owned(), ranges);
        Ok(n)
    }

    pub fn check(&self, bot: &Bot, ip: IpAddr) -> Proof {
        let mut known = 0;
        for feed in bot.feeds {
            if let Some(ranges) = self.ranges.get(*feed) {
                known += 1;
                if ranges.iter().any(|r| r.contains(ip)) {
                    return Proof::Proven;
                }
            }
        }
        // Only a complete set of lists can show that an address is not on them.
        if known > 0 && known == bot.feeds.len() { Proof::Impostor } else { Proof::Unproven }
    }

    pub fn lane(&self, bot: &Bot, ip: IpAddr) -> Lane {
        match self.check(bot, ip) {
            Proof::Proven => bot.lane,
            Proof::Unproven => Lane::Collector,
            Proof::Impostor => Lane::Impostor,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bot(name: &str) -> &'static Bot {
        BOTS.iter().find(|b| b.name == name).unwrap()
    }

    #[test]
    fn real_user_agents_match_the_right_bot() {
        for (ua, name) in [
            ("Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)", "Googlebot"),
            ("Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko; compatible; Claude-User/1.0; +Claude-User@anthropic.com)", "Claude-User"),
            ("Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko; compatible; ClaudeBot/1.0; +claudebot@anthropic.com)", "ClaudeBot"),
            ("Mozilla/5.0 (compatible; OAI-SearchBot/1.3; robots.txt; +https://openai.com/searchbot)", "OAI-SearchBot"),
            ("meta-externalagent/1.1 (+https://developers.facebook.com/docs/sharing/webmasters/crawler)", "Meta"),
            ("SomeNewThing-Crawler/0.1", "Other bot"),
        ] {
            assert_eq!(claimed(ua).map(|b| b.name), Some(name), "{ua}");
        }
        for person in [
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36",
            "Mozilla/5.0 (iPhone; CPU iPhone OS 19_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.1 Mobile/15E148 Safari/604.1",
            "Mozilla/5.0 (X11; Linux x86_64; rv:146.0) Gecko/20100101 Firefox/146.0",
            "Mozilla/5.0 (Linux; Android 16; CUBOT X70) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Mobile Safari/537.36",
            "git/2.52.0",
            "",
        ] {
            assert_eq!(claimed(person), None, "{person}");
        }
    }

    #[test]
    fn address_ranges() {
        let r = Range::parse("66.249.64.0/27").unwrap();
        assert!(r.contains("66.249.64.31".parse().unwrap()));
        assert!(!r.contains("66.249.64.32".parse().unwrap()));
        assert!(r.contains("::ffff:66.249.64.1".parse().unwrap()), "IPv4 written as IPv6");
        let six = Range::parse("2001:4860:4801:10::/64").unwrap();
        assert!(six.contains("2001:4860:4801:10::9".parse().unwrap()));
        assert!(!six.contains("2001:4860:4801:11::9".parse().unwrap()));
        assert!(Range::parse("0.0.0.0/0").unwrap().contains("8.8.8.8".parse().unwrap()));
        assert!(!Range::parse("::/0").unwrap().contains("8.8.8.8".parse().unwrap()));
        for bad in ["", "1.2.3.4/33", "::/129", "x/8", "1.2.3/8"] {
            assert_eq!(Range::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_name_is_proven_unproven_or_false() {
        let mut d = Directory::default();
        let gpt = bot("GPTBot");
        let (real, fake) = ("132.196.86.7".parse().unwrap(), "203.0.113.9".parse().unwrap());
        assert_eq!(d.check(gpt, fake), Proof::Unproven, "no list yet");
        d.load(gpt.feeds[0], br#"{"creationTime":"x","prefixes":[{"ipv4Prefix":"132.196.86.0/24"}]}"#).unwrap();
        assert_eq!(d.lane(gpt, real), Lane::Collector);
        assert_eq!(d.lane(gpt, fake), Lane::Impostor);
        assert_eq!(d.check(bot("Meta"), fake), Proof::Unproven, "Meta publishes no list");
    }

    #[test]
    fn one_missing_list_never_makes_an_impostor() {
        let mut d = Directory::default();
        d.load(GOOGLE[0], br#"{"prefixes":[{"ipv4Prefix":"66.249.64.0/27"}]}"#).unwrap();
        assert_eq!(d.check(bot("Googlebot"), "192.178.6.1".parse().unwrap()), Proof::Unproven);
        assert_eq!(d.check(bot("Googlebot"), "66.249.64.5".parse().unwrap()), Proof::Proven);
    }

    #[test]
    fn broken_lists_are_ignored() {
        let mut d = Directory::default();
        for bad in ["", "<html>", "{}", r#"{"prefixes":[]}"#, r#"{"prefixes":[{"ipv4Prefix":"0.0.0.0/0"}]}"#] {
            assert!(d.load(GOOGLE[0], bad.as_bytes()).is_err(), "{bad}");
        }
        assert!(d.ranges.is_empty());
    }
}
