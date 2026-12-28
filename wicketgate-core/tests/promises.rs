//! What the engine promises, whatever the traffic looks like.

use proptest::prelude::*;
use wicketgate_core::gate::{Gate, Request};
use wicketgate_core::line::Line;
use wicketgate_core::{Act, Door, Lane, Limits, Settings, Signer, Verdict, Visit};

fn lane() -> impl Strategy<Value = Lane> {
    prop::sample::select(&Lane::ALL[..])
}

/// Everybody who has to ask for time. `Open` paths never do, and impostors get none.
fn asking() -> impl Strategy<Value = Lane> {
    prop::sample::select(vec![Lane::Regular, Lane::Newcomer, Lane::Search, Lane::Assistant, Lane::Stranger, Lane::Collector])
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    /// However many ask, and for however much, the time handed out never exceeds what the budget
    /// has gained since the start plus the burst it may have saved up. The last request may go
    /// over: a page is let in whole. This is about pages whose cost is known; a wrong guess is
    /// only put right when the page is done. No page counts for more than a full bucket here,
    /// see `a_page_dearer_than_the_bucket_is_partly_forgiven`.
    #[test]
    fn it_never_spends_more_than_the_budget(
        capacity in 0.5f64..16.0,
        target in 0.2f64..1.0,
        traffic in prop::collection::vec((0.0f64..0.4, asking(), 1.0f64..3000.0, 0u64..6, 0.0f64..30.0), 1..400),
    ) {
        let limits = Limits { capacity, target, ..Limits::default() };
        let bucket_s = capacity * target * 8.0;
        let mut gate = Gate::new(limits, 0.0);
        let (mut now, mut spent, mut dearest) = (0.0, 0.0, 0.0f64);
        for (gap, lane, cost_ms, visitor, waited_s) in traffic {
            now += gap;
            let visitor = matches!(lane, Lane::Regular | Lane::Newcomer).then_some(visitor);
            if gate.decide(&Request { now, lane, cost_ms, visitor, waited_s, backlog_ms: 0.0 }) == Verdict::Admit {
                let cost_s = (cost_ms / 1000.0).min(bucket_s);
                spent += cost_s;
                dearest = dearest.max(cost_s);
            }
            let allowed = capacity * target * (now + 8.0) + dearest;
            prop_assert!(spent <= allowed + 1e-6, "{spent} s spent of {allowed} s at {now} s");
        }
    }

    /// Strangers as a group stay within their share, so they cannot use up what readers need.
    #[test]
    fn strangers_stay_within_their_share(
        traffic in prop::collection::vec((0.0f64..0.2, 1.0f64..2000.0, 0.0f64..12.0), 1..400),
    ) {
        let limits = Limits::default();
        let mut gate = Gate::new(limits, 0.0);
        let (mut now, mut spent, mut dearest) = (0.0, 0.0, 0.0f64);
        for (gap, cost_ms, waited_s) in traffic {
            now += gap;
            if gate.decide(&Request { now, lane: Lane::Stranger, cost_ms, visitor: None, waited_s, backlog_ms: 0.0 }) == Verdict::Admit {
                spent += cost_ms / 1000.0;
                dearest = dearest.max(cost_ms / 1000.0);
            }
            let allowed = limits.capacity * limits.target * limits.strangers * (now + 8.0) + dearest;
            prop_assert!(spent <= allowed + 1e-6, "{spent} s spent of {allowed} s at {now} s");
        }
    }

    /// Under any flood of strangers, somebody who has been reading for a while and asks for a
    /// page every few seconds is let in every time.
    #[test]
    fn returning_readers_are_not_starved(
        flood in prop::collection::vec((0.002f64..0.1, 50.0f64..3000.0, 0.0f64..12.0), 200..1500),
        page_ms in 5.0f64..200.0,
        every in 2.0f64..6.0,
    ) {
        let mut gate = Gate::new(Limits::default(), 0.0);
        let (mut now, mut next) = (0.0, 5.0);
        for (gap, cost_ms, waited_s) in flood {
            now += gap;
            gate.decide(&Request { now, lane: Lane::Stranger, cost_ms, visitor: None, waited_s, backlog_ms: 0.0 });
            if now >= next {
                let v = gate.decide(&Request { now, lane: Lane::Regular, cost_ms: page_ms, visitor: Some(1), waited_s: 0.0, backlog_ms: 0.0 });
                prop_assert_eq!(v, Verdict::Admit, "a {} ms page at {} s", page_ms, now);
                next = now + every;
            }
        }
    }

    /// Whoever comes back when told to gets in within half a minute once the others have gone.
    /// The exception is in `collectors_never_get_the_dearest_pages`.
    #[test]
    fn waiting_pays(lane in asking(), cost_ms in 1.0f64..4000.0, before in 0usize..200) {
        let cost_ms = if lane == Lane::Collector { cost_ms.min(2200.0) } else { cost_ms };
        let mut gate = Gate::new(Limits::default(), 0.0);
        for _ in 0..before {
            gate.decide(&Request { now: 0.0, lane: Lane::Stranger, cost_ms: 800.0, visitor: None, waited_s: 12.0, backlog_ms: 0.0 });
            gate.decide(&Request { now: 0.0, lane, cost_ms, visitor: None, waited_s: 12.0, backlog_ms: 0.0 });
        }
        let mut now = 0.0;
        loop {
            match gate.decide(&Request { now, lane, cost_ms, visitor: None, waited_s: now, backlog_ms: 0.0 }) {
                Verdict::Admit => break,
                Verdict::Wait(s) => {
                    prop_assert!((1..=60).contains(&s));
                    now += f64::from(s);
                }
                Verdict::Refuse => prop_assert!(false, "refused"),
            }
            prop_assert!(now < 30.0, "still waiting after {now} s");
        }
    }

    /// The line sends everybody exactly once, never more at a time than there is room for,
    /// equals in the order they came, and nobody after somebody who was due later.
    #[test]
    fn the_line_is_fair(
        capacity in 0.3f64..6.0,
        crowd in prop::collection::vec((0.0f64..200.0, lane(), 9.0f64..2000.0, 0u8..4), 1..200),
    ) {
        let mut line = Line::new(capacity);
        let room = capacity.ceil().max(1.0) as u32;
        let (mut now, mut waiting) = (0.0, Vec::<(usize, Lane, f64, f64)>::new());
        let check = |line: &mut Line<usize>, waiting: &mut Vec<(usize, Lane, f64, f64)>| -> Result<(), TestCaseError> {
            while let Some(who) = line.call() {
                let i = waiting.iter().position(|w| w.0 == who).expect("sent twice");
                let me = waiting.remove(i);
                for other in &*waiting {
                    let same = other.1 == me.1 && other.2 == me.2;
                    prop_assert!(!same || other.0 > me.0, "an equal who came first is still waiting");
                    // Overtaking is bounded: at most eight times the cost of one's own page.
                    prop_assert!(me.3 <= other.3 + other.2 * 8.0 + 1e-6);
                }
                prop_assert!(line.working() <= room);
            }
            Ok(())
        };
        for (i, (gap, lane, cost, leaving)) in crowd.into_iter().enumerate() {
            now += gap;
            if line.enter(cost).is_none() {
                line.wait(now, lane, cost, i);
                waiting.push((i, lane, cost, now));
            }
            prop_assert!(line.working() <= room);
            for _ in 0..leaving.min(line.working() as u8) {
                line.leave();
                check(&mut line, &mut waiting)?;
            }
        }
        while line.working() > 0 {
            line.leave();
            check(&mut line, &mut waiting)?;
        }
        prop_assert!(waiting.is_empty() && line.waiting() == 0);
    }

    /// Whatever a host does with the door, in whatever order, nothing is lost or counted twice:
    /// once everybody has finished, it is as empty as it was, and all those in line were called
    /// or left.
    #[test]
    fn the_door_keeps_count(
        steps in prop::collection::vec((0.0f64..400.0, 0u8..10, 0usize..64, 0usize..5), 1..300),
        protect: bool,
    ) {
        let settings = Settings { protect, limits: Limits { capacity: 2.0, ..Limits::default() }, ..Settings::default() };
        let mut door = Door::new(settings, Signer::new([1; 32]), 9, 0.0);
        let paths = ["/", "/a/b", "/a/b/commit/0123456789abcdef", "/robots.txt", "/a/archive/1.zip"];
        let (mut now, mut at_site, mut in_line) = (0.0, Vec::new(), Vec::new());
        for (gap, what, which, path) in steps {
            now += gap;
            match what {
                0..=5 => {
                    let v = Visit {
                        now_ms: now, unix_s: 1_800_000_000 + (now / 1000.0) as u64, method: "GET", path: paths[path], query: None,
                        ip: None, user_agent: "x", accept: Some("text/html"), cookie: None, https: true, lane: (which % 3 == 0).then_some(Lane::Regular),
                    };
                    match door.arrive(&v).act {
                        Act::Go(t) => at_site.push(t),
                        Act::Line(t) => { prop_assert!(protect); in_line.push(t) }
                        Act::Reply(r) => { prop_assert!(protect); prop_assert_eq!(r.status, 503) }
                    }
                }
                6 if !at_site.is_empty() => door.answered(at_site[which % at_site.len()], 200, None, now),
                7 | 8 if !at_site.is_empty() => door.finish(at_site.swap_remove(which % at_site.len()), 1000, now),
                9 if !in_line.is_empty() => door.finish(in_line.swap_remove(which % in_line.len()), 0, now),
                _ => door.tick(now),
            }
            for t in door.called() {
                let i = in_line.iter().position(|x| *x == t).expect("called somebody who is not in line");
                at_site.push(in_line.remove(i));
            }
            let s = door.stats(now);
            prop_assert_eq!(s.in_flight as usize, at_site.len() + in_line.len());
            prop_assert_eq!(s.in_line, in_line.len());
            prop_assert!(in_line.is_empty() || door.next_tick().is_some(), "somebody waits and nothing will wake them");
        }
        while !at_site.is_empty() || !in_line.is_empty() {
            now += 10.0;
            match at_site.pop() {
                Some(t) => door.finish(t, 10, now),
                None => { now = door.next_tick().expect("nobody left to call them"); door.tick(now) }
            }
            for t in door.called() {
                in_line.retain(|x| *x != t);
                at_site.push(t);
            }
        }
        let s = door.stats(now);
        prop_assert_eq!((s.in_flight, s.in_line), (0, 0));
        prop_assert!(s.backlog_s.abs() < 1e-9);
    }
}

/// Not a promise but a limit, here so that nobody changes it by accident. A training crawler has
/// to leave 80% of the budget's eight seconds to others before it gets a page of 1.5 s or more,
/// so a page dearer than the other 20% is out of its reach even on an idle site.
#[test]
fn collectors_never_get_the_dearest_pages() {
    for (capacity, reach_ms) in [(2.0, 2240.0), (8.0, 8960.0)] {
        let ask = |cost_ms| {
            let mut gate = Gate::new(Limits { capacity, ..Limits::default() }, 0.0);
            gate.decide(&Request { now: 3600.0, lane: Lane::Collector, cost_ms, visitor: None, waited_s: 0.0, backlog_ms: 0.0 })
        };
        assert_eq!(ask(reach_ms * 0.99), Verdict::Admit);
        assert_ne!(ask(reach_ms * 1.01), Verdict::Admit);
    }
}

/// Another limit. The budget never goes further into debt than one full bucket, so that a single
/// monster of a page cannot lock everybody out for minutes. What it costs beyond that is not
/// made up for. With the default settings this concerns pages of more than 11 seconds.
#[test]
fn a_page_dearer_than_the_bucket_is_partly_forgiven() {
    let after = |cost_ms| {
        let mut gate = Gate::new(Limits::default(), 0.0);
        let open = Request { now: 0.0, lane: Lane::Open, cost_ms, visitor: None, waited_s: 0.0, backlog_ms: 0.0 };
        assert_eq!(gate.decide(&open), Verdict::Admit);
        // When the budget is back above zero.
        (0..1000).map(|i| f64::from(i) / 10.0).find(|t| gate.levels(*t).0 > 0.0).unwrap()
    };
    assert!((after(16_800.0) - 4.0).abs() < 0.2, "1.5 buckets leave half a bucket of debt, four seconds");
    assert!((after(22_400.0) - 8.0).abs() < 0.2, "two leave a full one, eight seconds");
    assert!((after(90_000.0) - 8.0).abs() < 0.2, "and so does everything beyond");
}
