//! Ties cost and budget together: what a request is likely to cost, whether it may use the
//! site now, and what it taught us once it is done.

use core::cell::Cell;

use crate::cost::{CostModel, Sample, service_time};
use crate::gate::{Gate, Lane, Limits, Request, Verdict};
use crate::pass::{Kind, PASS_DAYS, TICKET_S, Token};

/// A ticket is ripe after this long.
pub const RIPE_S: u64 = 4;
/// Someone still here after this long is a regular.
pub const SETTLED_S: u64 = 60;

/// Who is asking, as far as anybody knows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Who {
    pub lane: Lane,
    /// Set for visitors who hold a pass or a ticket, or are known in some other way.
    pub visitor: Option<u64>,
    /// How long they have been waiting.
    pub waited_s: f64,
    pub token: Option<Token>,
    pub why: &'static str,
}

impl Who {
    /// Somebody the host has placed in a lane itself.
    pub fn known(lane: Lane, why: &'static str) -> Self {
        Self { lane, visitor: None, waited_s: 0.0, token: None, why }
    }

    /// Nobody we know.
    pub fn stranger() -> Self {
        Self::known(Lane::Stranger, "first visit")
    }

    /// The holder of a genuine pass or ticket.
    pub fn holding(t: Token, unix_s: u64) -> Self {
        let age = unix_s.saturating_sub(t.issued);
        let (lane, why) = match t.kind {
            Kind::Pass if age >= SETTLED_S => (Lane::Regular, "has been here a while"),
            Kind::Pass => (Lane::Newcomer, "arrived a moment ago"),
            Kind::Ticket if age >= RIPE_S => (Lane::Newcomer, "waited their turn"),
            Kind::Ticket => (Lane::Stranger, "came back too soon"),
        };
        let waited_s = if t.kind == Kind::Ticket { age as f64 } else { 0.0 };
        Self { lane, visitor: Some(t.id), waited_s, token: Some(t), why }
    }
}

/// One request, when it comes in.
#[derive(Clone, Copy, Debug)]
pub struct Arrival<'a> {
    /// Seconds on any steady clock.
    pub now_s: f64,
    /// Seconds since 1970, for the cookies.
    pub unix_s: u64,
    pub path: &'a str,
    pub query: Option<&'a str>,
    /// A person is looking at this, so a page beats a status code.
    pub wants_page: bool,
    /// Whether to act on the verdict, or only to form one.
    pub protect: bool,
}

/// A cookie to hand out, and how many seconds it lasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Issue {
    pub token: Token,
    pub life_s: u64,
}

#[derive(Debug)]
pub struct Decision {
    pub lane: Lane,
    pub verdict: Verdict,
    /// What to do: the verdict, or `Admit` while observing.
    pub act: Verdict,
    pub expected_ms: f64,
    pub issue: Option<Issue>,
    pub why: &'static str,
    /// A person is looking at this, so a page beats a status code.
    pub wants_page: bool,
    /// Still counted as work the site has ahead of it.
    queued: Cell<bool>,
}

impl Decision {
    /// For requests that never reach the site and cost it nothing.
    pub fn aside(lane: Lane, why: &'static str, wants_page: bool) -> Self {
        Self { lane, verdict: Verdict::Admit, act: Verdict::Admit, expected_ms: 0.0, issue: None, why, wants_page, queued: Cell::new(false) }
    }
}

/// How the site answered.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Answer {
    pub status: u16,
    /// From reaching the site to the start of its answer.
    pub work_ms: f64,
    /// The same, with the time spent in line here.
    pub total_ms: f64,
    pub bytes: u64,
    /// Average number of requests the site was working on.
    pub company: f64,
}

/// The budget, the costs, and the work the site has ahead of it.
pub struct Engine {
    capacity: f64,
    block_collectors: bool,
    pub gate: Gate,
    pub costs: CostModel,
    in_flight: u32,
    /// Expected work of the requests the site has not answered yet.
    backlog_ms: f64,
}

impl Engine {
    /// `block_collectors` refuses training crawlers instead of giving them a small share.
    pub fn new(limits: Limits, block_collectors: bool, now_s: f64) -> Self {
        Self {
            capacity: limits.capacity,
            block_collectors,
            gate: Gate::new(limits, now_s),
            costs: CostModel::default(),
            in_flight: 0,
            backlog_ms: 0.0,
        }
    }

    /// Admitted requests that are not finished.
    pub fn in_flight(&self) -> u32 {
        self.in_flight
    }

    /// Seconds the site needs for the requests it has not answered yet.
    pub fn backlog_s(&self) -> f64 {
        self.backlog_ms / 1000.0 / self.capacity
    }

    /// Decides what happens to a request. Calls to this and `finish` must come in pairs when the
    /// request is sent on. `fresh_id` makes a random number for a visitor who has none.
    pub fn arrive(&mut self, a: &Arrival, who: &Who, fresh_id: impl FnOnce() -> u64) -> Decision {
        let expected_ms = self.costs.estimate(a.path, a.query);
        let verdict = if who.lane == Lane::Collector && self.block_collectors {
            Verdict::Refuse
        } else {
            self.gate.decide(&Request {
                now: a.now_s,
                lane: who.lane,
                cost_ms: expected_ms,
                visitor: who.visitor,
                waited_s: who.waited_s,
                backlog_ms: self.backlog_ms,
            })
        };
        let act = if a.protect { verdict } else { Verdict::Admit };

        // No cookie is set on a quiet site: it has no reason to tell visitors apart.
        let mut issue = None;
        if a.wants_page && matches!(who.lane, Lane::Stranger | Lane::Newcomer) && a.protect {
            let has = who.token.map(|t| t.kind);
            let kind = match act {
                Verdict::Admit if has == Some(Kind::Pass) => None,
                Verdict::Admit if has.is_some() || self.gate.under_pressure(a.now_s) => Some((Kind::Pass, PASS_DAYS * 86_400)),
                Verdict::Wait(_) if has.is_none() => Some((Kind::Ticket, TICKET_S)),
                _ => None,
            };
            issue = kind.map(|(kind, life_s)| Issue { token: Token { kind, id: who.visitor.unwrap_or_else(fresh_id), issued: a.unix_s }, life_s });
        }
        // A ticket that is not ripe yet only needs the time that is left.
        let act = match (act, who.token) {
            (Verdict::Wait(_), Some(t)) if t.kind == Kind::Ticket && who.lane == Lane::Stranger => {
                Verdict::Wait((RIPE_S.saturating_sub(a.unix_s.saturating_sub(t.issued)) as u32).max(1))
            }
            (act, _) => act,
        };
        if act == Verdict::Admit {
            self.in_flight += 1;
            // While observing, requests that would have waited are not part of the preview's queue.
            if verdict == Verdict::Admit {
                self.backlog_ms += expected_ms;
            }
        }
        Decision {
            lane: who.lane,
            verdict,
            act,
            expected_ms,
            issue,
            why: who.why,
            wants_page: a.wants_page,
            queued: Cell::new(verdict == Verdict::Admit),
        }
    }

    /// The site has begun to answer, so its work on this request is done.
    pub fn answered(&mut self, d: &Decision) {
        if d.queued.replace(false) {
            self.backlog_ms = (self.backlog_ms - d.expected_ms).max(0.0);
        }
    }

    /// Called once for every admitted request. `answer` is `None` if it never got one. Returns
    /// what the request really cost.
    pub fn finish(&mut self, d: &Decision, path: &str, query: Option<&str>, answer: Option<&Answer>) -> Option<Sample> {
        self.answered(d);
        self.in_flight = self.in_flight.saturating_sub(1);
        let a = answer?;
        let used = service_time(a.work_ms, a.bytes, a.company, self.capacity);
        // Error pages and redirects say nothing about what the real page costs.
        if a.status < 300 {
            self.costs.learn(path, query, used, matches!(d.lane, Lane::Stranger | Lane::Collector));
        }
        if d.verdict == Verdict::Admit {
            self.gate.settle(d.lane, d.expected_ms, used.ms);
        }
        Some(used)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(now_s: f64, path: &str) -> Arrival<'_> {
        Arrival { now_s, unix_s: 1_800_000_000 + now_s as u64, path, query: None, wants_page: true, protect: true }
    }

    #[test]
    fn a_quiet_site_hands_out_no_cookie() {
        let mut e = Engine::new(Limits::default(), false, 0.0);
        let d = e.arrive(&page(0.0, "/"), &Who::stranger(), || 1);
        assert_eq!((d.act, d.issue), (Verdict::Admit, None));
        assert_eq!(e.in_flight(), 1);
        assert_eq!(e.finish(&d, "/", None, None), None);
        assert_eq!((e.in_flight(), e.backlog_s()), (0, 0.0));
    }

    #[test]
    fn a_redirect_teaches_nothing_and_is_still_charged() {
        let mut e = Engine::new(Limits::default(), false, 0.0);
        let d = e.arrive(&page(0.0, "/old"), &Who::stranger(), || 1);
        let answer = Answer { status: 301, work_ms: 700.0, total_ms: 700.0, bytes: 0, company: 1.0 };
        assert_eq!(e.finish(&d, "/old", None, Some(&answer)), Some(Sample::measured(700.0)));
        assert_eq!(e.costs.estimate("/old", None), crate::cost::UNKNOWN_MS);
        assert!(e.gate.levels(0.0).0 < 0.95);
    }

    #[test]
    fn collectors_can_be_turned_away() {
        for (block, act) in [(false, Verdict::Admit), (true, Verdict::Refuse)] {
            let mut e = Engine::new(Limits::default(), block, 0.0);
            assert_eq!(e.arrive(&page(0.0, "/"), &Who::known(Lane::Collector, "says so"), || 1).act, act);
        }
    }
}
