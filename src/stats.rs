//! What happened, for the dashboard and for `/metrics`. Fixed size, whatever the traffic.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;

use serde::Serialize;

use crate::gate::{Lane, Verdict};

const SECONDS: usize = 180;
const RECENT: usize = 40;
const MAX_ADDRESSES: usize = 100_000;
const LANES: usize = Lane::ALL.len();

#[derive(Clone, Copy, Default, Serialize)]
pub struct Count {
    pub admitted: u64,
    pub waited: u64,
    pub refused: u64,
    /// Origin time used, in milliseconds.
    pub used_ms: f64,
}

#[derive(Clone, Copy, Default)]
struct Second {
    at: u64,
    lanes: [Count; LANES],
    served: u32,
    latency_ms: f64,
}

#[derive(Clone, Serialize)]
pub struct Event {
    pub at: u64,
    pub lane: Lane,
    pub verdict: &'static str,
    pub path: String,
    pub cost_ms: f64,
    pub who: String,
    pub why: &'static str,
}

#[derive(Clone, Default, Serialize)]
pub struct BotCount {
    pub proof: &'static str,
    #[serde(flatten)]
    pub count: Count,
}

pub struct Stats {
    seconds: Box<[Second]>,
    pub total: [Count; LANES],
    /// By name and proof, so a liar never shares a line with the real one.
    pub bots: HashMap<(String, &'static str), BotCount>,
    recent: VecDeque<Event>,
    addresses: HashMap<IpAddr, u32>,
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            seconds: vec![Second::default(); SECONDS].into(),
            total: Default::default(),
            bots: HashMap::new(),
            recent: VecDeque::new(),
            addresses: HashMap::new(),
        }
    }
}

#[derive(Serialize)]
pub struct Point {
    pub at: u64,
    pub admitted: [u64; LANES],
    pub waited: u64,
    pub refused: u64,
    pub used_ms: f64,
    pub latency_ms: Option<f64>,
}

impl Stats {
    fn second(&mut self, at: u64) -> &mut Second {
        let s = &mut self.seconds[at as usize % SECONDS];
        if s.at != at {
            *s = Second { at, ..Second::default() };
        }
        s
    }

    pub fn arrived(&mut self, e: Event, verdict: Verdict, ip: IpAddr, bot: Option<(&str, &'static str)>) {
        let lane = e.lane as usize;
        let bump = |c: &mut Count| match verdict {
            Verdict::Admit => c.admitted += 1,
            Verdict::Wait(_) => c.waited += 1,
            Verdict::Refuse => c.refused += 1,
        };
        bump(&mut self.second(e.at).lanes[lane]);
        bump(&mut self.total[lane]);
        if let Some((name, proof)) = bot {
            let key = (name.to_owned(), proof);
            if self.bots.len() < 64 || self.bots.contains_key(&key) {
                let b = self.bots.entry(key).or_default();
                b.proof = proof;
                bump(&mut b.count);
            }
        }
        if self.addresses.len() < MAX_ADDRESSES || self.addresses.contains_key(&ip) {
            *self.addresses.entry(ip).or_default() += 1;
        }
        if self.recent.len() == RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(e);
    }

    pub fn finished(&mut self, at: u64, lane: Lane, used_ms: f64, latency_ms: f64) {
        self.total[lane as usize].used_ms += used_ms;
        let s = self.second(at);
        s.lanes[lane as usize].used_ms += used_ms;
        s.served += 1;
        s.latency_ms += latency_ms;
    }

    /// The last `n` whole seconds, oldest first.
    pub fn history(&self, now: u64, n: u64) -> Vec<Point> {
        (now.saturating_sub(n)..now)
            .map(|at| {
                let empty = Second::default();
                let s = Some(&self.seconds[at as usize % SECONDS]).filter(|s| s.at == at).unwrap_or(&empty);
                Point {
                    at,
                    admitted: s.lanes.map(|c| c.admitted),
                    waited: s.lanes.iter().map(|c| c.waited).sum(),
                    refused: s.lanes.iter().map(|c| c.refused).sum(),
                    used_ms: s.lanes.iter().map(|c| c.used_ms).sum(),
                    latency_ms: (s.served > 0).then(|| s.latency_ms / f64::from(s.served)),
                }
            })
            .collect()
    }

    pub fn recent(&self) -> impl Iterator<Item = &Event> {
        self.recent.iter().rev()
    }

    /// Distinct addresses, and how many of them made at most two requests.
    pub fn addresses(&self) -> (usize, usize) {
        (self.addresses.len(), self.addresses.values().filter(|n| **n <= 2).count())
    }
}

/// Enough of an address to recognise a pattern, not enough to identify a person.
pub fn shorten(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(a) => {
            let [a, b, c, _] = a.octets();
            format!("{a}.{b}.{c}.x")
        }
        IpAddr::V6(a) => {
            let [a, b, c, ..] = a.segments();
            format!("{a:x}:{b:x}:{c:x}::")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(at: u64, lane: Lane) -> Event {
        Event { at, lane, verdict: "admit", path: "/".into(), cost_ms: 1.0, who: String::new(), why: "" }
    }

    #[test]
    fn history_forgets_old_seconds() {
        let mut s = Stats::default();
        let ip = "192.0.2.1".parse().unwrap();
        s.arrived(event(1000, Lane::Stranger), Verdict::Admit, ip, None);
        s.finished(1000, Lane::Stranger, 40.0, 80.0);
        let h = s.history(1010, 60);
        assert_eq!(h.len(), 60);
        assert_eq!(h[50].admitted[Lane::Stranger as usize], 1);
        assert_eq!(h[50].latency_ms, Some(80.0));
        // The same slot, one full turn later.
        assert_eq!(s.history(1010 + SECONDS as u64, 60)[50].admitted[Lane::Stranger as usize], 0);
        assert_eq!(s.total[Lane::Stranger as usize].admitted, 1);
    }

    #[test]
    fn memory_stays_bounded() {
        let mut s = Stats::default();
        for i in 0..200_000u32 {
            s.arrived(event(5, Lane::Stranger), Verdict::Wait(4), IpAddr::V4(i.into()), Some((&format!("bot{i}"), "unproven")));
        }
        assert_eq!(s.addresses.len(), MAX_ADDRESSES);
        assert_eq!(s.recent.len(), RECENT);
        assert_eq!(s.bots.len(), 64);
    }

    #[test]
    fn addresses_are_shortened() {
        assert_eq!(shorten("203.0.113.77".parse().unwrap()), "203.0.113.x");
        assert_eq!(shorten("2001:db8:a:b::1".parse().unwrap()), "2001:db8:a::");
    }
}
