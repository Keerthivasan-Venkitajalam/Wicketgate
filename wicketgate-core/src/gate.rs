//! The decision: may this request use the origin now, or does it wait?
//!
//! The origin's time is one bucket that refills at the rate the origin can really work.
//! Every request is charged what its kind of page usually costs. Each lane must leave some
//! of the bucket for the lanes before it, so when time runs short the most expensive
//! requests from the least known visitors stop first, and people already browsing stop last.
//! Nobody is judged by address or browser name, because both are free to change.

use alloc::collections::BTreeMap;

use crate::math;

/// Who is asking, most trusted first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(rename_all = "lowercase"))]
pub enum Lane {
    /// Paths the owner always lets through (git, feeds, health checks).
    Open,
    /// Came through the gate earlier and is still here.
    Regular,
    /// Just waited its turn, or arrived moments ago.
    Newcomer,
    /// A proven search engine, link preview or monitor.
    Search,
    /// A proven assistant fetching a page because a person asked.
    Assistant,
    /// Nobody we know. Most people start here, and so does every disguised crawler.
    Stranger,
    /// Proven crawlers that collect training data, and bots whose name cannot be checked.
    Collector,
    /// Claims to be a bot it is not.
    Impostor,
}

impl Lane {
    pub const ALL: [Self; 8] =
        [Self::Open, Self::Regular, Self::Newcomer, Self::Search, Self::Assistant, Self::Stranger, Self::Collector, Self::Impostor];

    /// The lane a name stands for.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Regular => "regular",
            Self::Newcomer => "newcomer",
            Self::Search => "search",
            Self::Assistant => "assistant",
            Self::Stranger => "stranger",
            Self::Collector => "collector",
            Self::Impostor => "impostor",
        }
    }

    /// How many seconds of unanswered work this lane may join. A growing backlog is the first
    /// sign that the origin is slower than the budget believes.
    fn patience(self) -> f64 {
        match self {
            Self::Open => f64::INFINITY,
            Self::Regular => 6.0,
            Self::Newcomer => 2.5,
            Self::Search | Self::Assistant => 1.5,
            Self::Stranger => 1.0,
            Self::Collector | Self::Impostor => 0.5,
        }
    }

    /// Share of the bucket this lane must leave for others.
    fn reserve(self) -> f64 {
        match self {
            Self::Open | Self::Regular => 0.0,
            Self::Newcomer => 0.10,
            Self::Search | Self::Assistant => 0.20,
            Self::Stranger => 0.30,
            Self::Collector => 0.45,
            Self::Impostor => 1.0,
        }
    }
}

/// What the gate says to one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Now.
    Admit,
    /// Not now: come back in this many seconds.
    Wait(u32),
    /// Not at all.
    Refuse,
}

/// What the origin can do, and how that is shared out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// How many requests the origin can work on at once.
    pub capacity: f64,
    /// How busy the origin may be kept, 0 to 1.
    pub target: f64,
    /// Most of that time strangers may use together, 0 to 1.
    pub strangers: f64,
    /// Most of that time training crawlers may use together, 0 to 1.
    pub collectors: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { capacity: 2.0, target: 0.7, strangers: 0.4, collectors: 0.1 }
    }
}

/// Seconds of work each bucket can hold.
const BURST_S: f64 = 8.0;
/// How long a person waits the first time.
const WAIT_S: f64 = 4.0;
/// Waiting this long removes every reserve, so nobody is overtaken forever.
const PATIENCE_S: f64 = 12.0;
/// A ticket is worth at most this much waiting. More has to be earned by coming back.
const TICKET_WORTH_S: f64 = 6.0;
/// Someone who stays away this long after being told to wait starts again.
const AWAY_S: f64 = 30.0;
/// Cheaper requests than this never line up.
pub const LIGHT_MS: f64 = 8.0;
const MAX_VISITORS: usize = 50_000;

#[derive(Clone, Copy, Debug)]
struct Bucket {
    level: f64,
    burst: f64,
    per_s: f64,
    at: f64,
}

impl Bucket {
    fn new(per_s: f64, now: f64) -> Self {
        let burst = per_s * BURST_S;
        Self { level: burst, burst, per_s, at: now }
    }

    fn refill(&mut self, now: f64) {
        if now > self.at {
            self.level = (self.level + (now - self.at) * self.per_s).min(self.burst);
            self.at = now;
        }
    }

    fn take(&mut self, ms: f64) {
        // Bounded debt, so one flood of always-open requests cannot lock everyone out for long.
        self.level = (self.level - ms).max(-self.burst);
    }

    /// Whether `ms` can be taken while leaving `reserve` of the bucket.
    fn has(&self, ms: f64, reserve: f64) -> bool {
        // A page dearer than the bucket is possible once the bucket is nearly full.
        self.level - reserve * self.burst >= ms.min(self.burst * 0.35)
    }

    fn seconds_until(&self, ms: f64, reserve: f64) -> f64 {
        ((reserve * self.burst + ms.min(self.burst * 0.35) - self.level) / self.per_s).max(0.0)
    }
}

#[derive(Clone, Copy, Debug)]
struct Visitor {
    bucket: Bucket,
    /// Being held since when, and last told so when.
    held: Option<(f64, f64)>,
    /// Has spent the time on their ticket.
    served: bool,
}

/// One request, as far as the decision needs to know it.
#[derive(Clone, Copy, Debug)]
pub struct Request {
    /// Seconds on any steady clock.
    pub now: f64,
    pub lane: Lane,
    pub cost_ms: f64,
    /// Set for visitors who hold a pass.
    pub visitor: Option<u64>,
    /// How long a newcomer has been waiting.
    pub waited_s: f64,
    /// Expected work of requests the origin has not answered yet.
    pub backlog_ms: f64,
}

/// The budget: who may use the origin's time now, and who has to wait.
pub struct Gate {
    limits: Limits,
    origin: Bucket,
    strangers: Bucket,
    collectors: Bucket,
    visitors: BTreeMap<u64, Visitor>,
}

impl Gate {
    pub fn new(limits: Limits, now: f64) -> Self {
        let per_s = limits.capacity * 1000.0 * limits.target;
        Self {
            limits,
            origin: Bucket::new(per_s, now),
            strangers: Bucket::new(per_s * limits.strangers, now),
            collectors: Bucket::new(per_s * limits.collectors, now),
            visitors: BTreeMap::new(),
        }
    }

    /// Lets one request in and charges it, or says how long to wait.
    pub fn decide(&mut self, r: &Request) -> Verdict {
        self.origin.refill(r.now);
        self.strangers.refill(r.now);
        self.collectors.refill(r.now);
        let cost = r.cost_ms.max(0.1);
        // Cost comes before trust. The dearer a page, the fuller the bucket has to be, so the
        // level settles where heavy pages stop and light ones, even from strangers, still fit.
        let heavy = 0.35 * math::sqrt((cost / 1500.0).min(1.0));
        let lane = |l: Lane| l.reserve() * (cost / 300.0).min(1.0) + heavy;

        let mut since = r.now;
        let (ok, wait) = match r.lane {
            Lane::Impostor => return Verdict::Refuse,
            Lane::Open => (true, 0.0),
            Lane::Regular | Lane::Newcomer => {
                let me = self.visitor(r.visitor, r.now);
                let ticket = if me.served { 0.0 } else { r.waited_s.min(TICKET_WORTH_S) };
                since = match me.held {
                    Some((since, last)) if r.now - last < AWAY_S => since,
                    _ => r.now - ticket,
                };
                let patience = (1.0 - (r.now - since) / PATIENCE_S).clamp(0.0, 1.0);
                let reserve = if r.lane == Lane::Newcomer { lane(r.lane) * patience } else { 0.0 };
                let (origin, own) = (&self.origin, me.bucket);
                (origin.has(cost, reserve) && own.has(cost, 0.0), origin.seconds_until(cost, reserve).max(own.seconds_until(cost, 0.0)))
            }
            Lane::Search | Lane::Assistant => (self.origin.has(cost, lane(r.lane)), self.origin.seconds_until(cost, lane(r.lane))),
            Lane::Stranger | Lane::Collector => {
                let own = if r.lane == Lane::Stranger { &self.strangers } else { &self.collectors };
                (self.origin.has(cost, lane(r.lane)) && own.has(cost, heavy), WAIT_S)
            }
        };
        let backlog_s = r.backlog_ms / 1000.0 / self.limits.capacity;
        // A stylesheet is not worth a queue, and a page without one is not worth much.
        let queue = if cost <= LIGHT_MS {
            0.0
        } else {
            // Light pages overtake the line, so its length matters less to them.
            backlog_s - r.lane.patience() * (300.0 / cost).clamp(1.0, 6.0)
        };
        if !ok || queue > 0.0 {
            let wait = wait.max(queue);
            if let Some(me) = r.visitor.and_then(|v| self.visitors.get_mut(&v)) {
                me.held = Some((since, r.now));
            }
            return Verdict::Wait(math::ceil(wait.clamp(1.0, 60.0)));
        }
        self.origin.take(cost);
        match r.lane {
            Lane::Stranger => self.strangers.take(cost),
            Lane::Collector => self.collectors.take(cost),
            Lane::Regular | Lane::Newcomer => {
                if let Some(me) = r.visitor.and_then(|v| self.visitors.get_mut(&v)) {
                    me.bucket.take(cost);
                    // The stylesheet of the page before is not what they were waiting for.
                    if cost > LIGHT_MS {
                        (me.held, me.served) = (None, true);
                    }
                }
            }
            _ => {}
        }
        Verdict::Admit
    }

    /// One visitor can use a quarter of the origin, in bursts.
    fn visitor(&mut self, id: Option<u64>, now: f64) -> Visitor {
        let fresh = Visitor { bucket: Bucket::new(self.limits.capacity * 250.0, now), held: None, served: false };
        let Some(id) = id else { return fresh };
        if self.visitors.len() >= MAX_VISITORS && !self.visitors.contains_key(&id) {
            // A bucket untouched long enough to be full again carries no information.
            self.visitors.retain(|_, v| now - v.bucket.at < BURST_S);
            if self.visitors.len() >= MAX_VISITORS {
                self.visitors.clear();
            }
        }
        let v = self.visitors.entry(id).or_insert(fresh);
        v.bucket.refill(now);
        *v
    }

    /// Corrects the bucket once the real cost is known.
    pub fn settle(&mut self, lane: Lane, expected_ms: f64, actual_ms: f64) {
        let extra = actual_ms - expected_ms.max(0.1);
        for b in core::iter::once(&mut self.origin).chain(match lane {
            Lane::Stranger => Some(&mut self.strangers),
            Lane::Collector => Some(&mut self.collectors),
            _ => None,
        }) {
            b.level = (b.level - extra).clamp(-b.burst, b.burst);
        }
    }

    /// How full the origin's bucket and the strangers' bucket are, 0 to 1.
    pub fn levels(&mut self, now: f64) -> (f64, f64) {
        self.origin.refill(now);
        self.strangers.refill(now);
        ((self.origin.level / self.origin.burst).max(0.0), (self.strangers.level / self.strangers.burst).max(0.0))
    }

    /// Whether the site is busy enough that telling visitors apart matters.
    pub fn under_pressure(&mut self, now: f64) -> bool {
        let (origin, strangers) = self.levels(now);
        origin < 0.8 || strangers < 0.8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(now: f64, lane: Lane, cost_ms: f64, visitor: Option<u64>) -> Request {
        Request { now, lane, cost_ms, visitor, waited_s: 0.0, backlog_ms: 0.0 }
    }

    /// Offers `rate` requests a second for `secs` and returns the origin time admitted, in ms.
    fn flood(g: &mut Gate, from: f64, secs: f64, rate: f64, lane: Lane, cost: f64) -> f64 {
        let n = (secs * rate) as u32;
        (0..n).filter(|i| g.decide(&ask(from + f64::from(*i) / rate, lane, cost, None)) == Verdict::Admit).count() as f64 * cost
    }

    #[test]
    fn nobody_is_overtaken_forever() {
        for cost in [60.0, 350.0, 800.0, 1500.0] {
            let mut g = Gate::new(Limits::default(), 0.0);
            let reserve = 0.10 * f64::min(cost / 300.0, 1.0) + 0.35 * f64::min(cost / 1500.0, 1.0).sqrt();
            // Others keep the bucket at half of what this page needs from someone who has not waited.
            let mut opened = |now: f64| {
                g.origin.refill(now);
                g.origin.level = reserve * g.origin.burst / 2.0 + cost;
                g.decide(&ask(now, Lane::Newcomer, cost, Some(7))) == Verdict::Admit
            };
            let waited = (0..60).find(|s| opened(f64::from(*s)));
            assert!(waited.is_some_and(|s| (1..=12).contains(&s)), "a page of {cost} ms: {waited:?}");
            // The next page has to be waited for again.
            assert!(!opened(61.0));
        }
    }

    #[test]
    fn a_ticket_helps_once() {
        let mut g = Gate::new(Limits::default(), 0.0);
        g.origin.level = g.origin.burst * 0.25;
        let old_ticket = |now| Request { waited_s: 600.0, ..ask(now, Lane::Newcomer, 350.0, Some(7)) };
        assert_eq!(g.decide(&old_ticket(0.0)), Verdict::Admit);
        g.origin.level = g.origin.burst * 0.25;
        assert!(matches!(g.decide(&old_ticket(0.0)), Verdict::Wait(_)), "the same ticket again");
    }

    #[test]
    fn a_quiet_site_lets_everyone_in() {
        let mut g = Gate::new(Limits::default(), 0.0);
        for i in 0..200 {
            let r = ask(f64::from(i), Lane::Stranger, 200.0, None);
            assert_eq!(g.decide(&r), Verdict::Admit, "request {i}");
        }
        assert!(!g.under_pressure(400.0));
    }

    #[test]
    fn strangers_together_never_exceed_their_share() {
        let l = Limits::default();
        let allowed = l.capacity * 1000.0 * l.target * l.strangers;
        for rate in [20.0, 200.0, 2000.0] {
            let mut g = Gate::new(l, 0.0);
            let used = flood(&mut g, 0.0, 120.0, rate, Lane::Stranger, 300.0);
            assert!(used <= allowed * (120.0 + BURST_S), "{rate}/s used {used} ms");
        }
    }

    #[test]
    fn regulars_keep_browsing_through_a_flood() {
        let mut g = Gate::new(Limits::default(), 0.0);
        let mut refused = 0;
        for i in 0..60_000u32 {
            let now = f64::from(i) / 500.0;
            g.decide(&ask(now, Lane::Stranger, 400.0, None));
            // Five people opening a 100 ms page every two seconds.
            if i % 200 == 0 {
                let who = u64::from(i / 200 % 5);
                refused += u32::from(g.decide(&ask(now, Lane::Regular, 100.0, Some(who))) != Verdict::Admit);
            }
        }
        assert_eq!(refused, 0);
    }

    #[test]
    fn light_pages_stay_open_while_heavy_ones_wait() {
        let mut g = Gate::new(Limits::default(), 0.0);
        flood(&mut g, 0.0, 30.0, 100.0, Lane::Stranger, 900.0);
        let (mut light, mut heavy) = (0, 0);
        for i in 0..100 {
            let now = 30.0 + f64::from(i) / 10.0;
            heavy += u32::from(g.decide(&ask(now, Lane::Stranger, 900.0, None)) == Verdict::Admit);
            light += u32::from(g.decide(&ask(now, Lane::Stranger, 5.0, None)) == Verdict::Admit);
        }
        assert_eq!(light, 100);
        assert!(heavy < 10, "{heavy}");
    }

    #[test]
    fn someone_who_waits_gets_in() {
        let mut g = Gate::new(Limits::default(), 0.0);
        flood(&mut g, 0.0, 60.0, 300.0, Lane::Stranger, 400.0);
        let Verdict::Wait(s) = g.decide(&ask(60.0, Lane::Stranger, 400.0, None)) else { panic!("should wait") };
        flood(&mut g, 60.0, f64::from(s), 300.0, Lane::Stranger, 400.0);
        let back = Request { waited_s: f64::from(s), ..ask(60.0 + f64::from(s), Lane::Newcomer, 400.0, Some(1)) };
        assert_eq!(g.decide(&back), Verdict::Admit);
    }

    #[test]
    fn nobody_new_joins_a_long_queue() {
        let mut g = Gate::new(Limits::default(), 0.0);
        let queued = |lane, seconds: f64| Request { backlog_ms: seconds * 2000.0, ..ask(100.0, lane, 400.0, Some(1)) };
        assert_eq!(g.decide(&queued(Lane::Stranger, 0.5)), Verdict::Admit);
        assert!(matches!(g.decide(&queued(Lane::Stranger, 3.0)), Verdict::Wait(_)));
        assert_eq!(g.decide(&queued(Lane::Regular, 3.0)), Verdict::Admit);
        assert_eq!(g.decide(&queued(Lane::Regular, 16.0)), Verdict::Wait(10));
        assert_eq!(g.decide(&queued(Lane::Open, 60.0)), Verdict::Admit);
        let light = Request { cost_ms: 60.0, ..queued(Lane::Stranger, 3.0) };
        assert_eq!(g.decide(&light), Verdict::Admit);
        let stylesheet = Request { cost_ms: 1.0, ..queued(Lane::Stranger, 60.0) };
        assert_eq!(g.decide(&stylesheet), Verdict::Admit);
    }

    /// Crawlers that keep cookies and wait their turn get in like anyone else, but only
    /// their light requests may crowd out nobody.
    #[test]
    fn patient_crawlers_on_heavy_pages_do_not_block_strangers_on_light_ones() {
        let mut g = Gate::new(Limits::default(), 0.0);
        let (mut light, mut asked) = (0, 0);
        for i in 0..6000u32 {
            let now = f64::from(i) / 50.0;
            g.decide(&Request { waited_s: 4.0, ..ask(now, Lane::Newcomer, 500.0, Some(u64::from(i))) });
            g.decide(&ask(now, Lane::Stranger, 500.0, None));
            if i % 50 == 0 && now > 20.0 {
                asked += 1;
                light += u32::from(g.decide(&ask(now, Lane::Stranger, 60.0, None)) == Verdict::Admit);
            }
        }
        assert!(light * 100 >= asked * 95, "{light} of {asked}");
    }

    #[test]
    fn one_visitor_cannot_take_the_whole_origin() {
        let l = Limits::default();
        let mut g = Gate::new(l, 0.0);
        let mut used = 0.0;
        for i in 0..60_000u32 {
            if g.decide(&ask(f64::from(i) / 1000.0, Lane::Regular, 200.0, Some(7))) == Verdict::Admit {
                used += 200.0;
            }
        }
        assert!(used <= l.capacity * 250.0 * (60.0 + BURST_S) + 200.0, "{used}");
    }

    #[test]
    fn a_page_dearer_than_the_whole_budget_is_still_reachable() {
        let mut g = Gate::new(Limits { capacity: 1.0, ..Limits::default() }, 0.0);
        assert_eq!(g.decide(&ask(100.0, Lane::Stranger, 60_000.0, None)), Verdict::Admit);
    }

    #[test]
    fn impostors_are_refused_and_open_paths_never_are() {
        let mut g = Gate::new(Limits::default(), 0.0);
        flood(&mut g, 0.0, 30.0, 500.0, Lane::Open, 900.0);
        assert_eq!(g.decide(&ask(30.0, Lane::Open, 900.0, None)), Verdict::Admit);
        assert_eq!(g.decide(&ask(30.0, Lane::Impostor, 1.0, None)), Verdict::Refuse);
    }

    #[test]
    fn many_visitors_do_not_grow_memory_without_bound() {
        let mut g = Gate::new(Limits { capacity: 1e6, ..Limits::default() }, 0.0);
        for v in 0..(MAX_VISITORS as u64 * 2) {
            g.decide(&ask(1.0, Lane::Regular, 1.0, Some(v)));
        }
        assert!(g.visitors.len() <= MAX_VISITORS);
    }
}
