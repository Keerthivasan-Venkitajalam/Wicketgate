//! The waiting line: the site gets no more requests at once than it can work on.
//!
//! The rest line up here, where the light and the trusted can go first. In the site's own
//! queue they could not, and everything would look equally slow.
//!
//! This file only keeps the order. Holding a request back and letting it go is up to the host,
//! which hands in whatever it needs for that (a channel, a number) and gets it back in turn.

use alloc::collections::BinaryHeap;
use core::cmp::Ordering;

use crate::gate::{LIGHT_MS, Lane};
use crate::math;

/// Things that are due at some time, earliest first. Of two due together, the first to come goes first.
pub(crate) struct Soonest<T> {
    heap: BinaryHeap<Due<T>>,
    added: u64,
}

struct Due<T> {
    at: f64,
    order: u64,
    what: T,
}

impl<T> PartialEq for Due<T> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl<T> Eq for Due<T> {}
impl<T> PartialOrd for Due<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl<T> Ord for Due<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        other.at.total_cmp(&self.at).then(other.order.cmp(&self.order))
    }
}

impl<T> Soonest<T> {
    pub fn new() -> Self {
        Self { heap: BinaryHeap::new(), added: 0 }
    }

    pub fn push(&mut self, at: f64, what: T) {
        self.added += 1;
        self.heap.push(Due { at, order: self.added, what });
    }

    pub fn next_at(&self) -> Option<f64> {
        self.heap.peek().map(|d| d.at)
    }

    pub fn pop(&mut self) -> Option<T> {
        self.heap.pop().map(|d| d.what)
    }

    pub fn len(&self) -> usize {
        self.heap.len()
    }
}

/// How many requests are at the site, and who goes next.
pub struct Line<T> {
    size: u32,
    working: u32,
    waiting: Soonest<T>,
}

impl<T> Line<T> {
    /// `capacity` is how many requests the site can work on at once.
    pub fn new(capacity: f64) -> Self {
        Self { size: math::ceil(capacity).max(1), working: 0, waiting: Soonest::new() }
    }

    /// Requests at the site now.
    pub fn working(&self) -> u32 {
        self.working
    }

    /// Requests in line, counting those who left without a word.
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// Goes to the site at once if there is room, or if the page is too light to line up for.
    /// Returns how many requests are there then, this one included, or `None` if it has to `wait`.
    pub fn enter(&mut self, cost_ms: f64) -> Option<u32> {
        (cost_ms <= LIGHT_MS || self.working < self.size).then(|| self.force())
    }

    /// Goes to the site at once, whether or not there is room.
    pub fn force(&mut self) -> u32 {
        self.working += 1;
        self.working
    }

    /// Joins the line. Dear requests from unknown visitors can wait longest; nobody waits for
    /// ever, because everyone who comes later is due later.
    pub fn wait(&mut self, now_ms: f64, lane: Lane, cost_ms: f64, who: T) {
        self.waiting.push(now_ms + cost_ms * urgency(lane), who);
    }

    /// One request is done with the site. Follow this with `call` until nobody answers.
    pub fn leave(&mut self) {
        self.working = self.working.saturating_sub(1);
    }

    /// The next in line, if there is room. They count as being at the site from now on, so if
    /// they turn out to have gone, `leave` on their behalf.
    pub fn call(&mut self) -> Option<T> {
        if self.working >= self.size {
            return None;
        }
        let next = self.waiting.pop()?;
        self.working += 1;
        Some(next)
    }
}

/// How many times the cost of its page a request may be overtaken by.
pub fn urgency(lane: Lane) -> f64 {
    match lane {
        Lane::Open | Lane::Regular => 1.0,
        Lane::Newcomer => 2.0,
        Lane::Search | Lane::Assistant => 3.0,
        Lane::Stranger => 4.0,
        Lane::Collector | Lane::Impostor => 8.0,
    }
}

/// How long one request may hold its place, in milliseconds. Pages that wait for something
/// else, such as long polling, must not keep everyone out.
pub fn hold_ms(cost_ms: f64) -> f64 {
    (cost_ms * 3.0).clamp(1000.0, 8000.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn the_light_and_the_trusted_go_first() {
        let mut l = Line::new(1.0);
        assert_eq!(l.enter(500.0), Some(1));
        for (name, lane, cost) in [
            ("heavy stranger", Lane::Stranger, 1500.0),
            ("light stranger", Lane::Stranger, 60.0),
            ("regular", Lane::Regular, 100.0),
            ("newcomer", Lane::Newcomer, 400.0),
        ] {
            assert_eq!(l.enter(cost), None);
            l.wait(0.0, lane, cost, name);
        }
        assert_eq!(l.enter(2.0), Some(2), "a stylesheet does not line up");
        l.leave();
        assert_eq!(l.call(), None, "no room yet");
        let mut order = Vec::new();
        l.leave();
        while let Some(who) = l.call() {
            order.push(who);
            l.leave();
        }
        assert_eq!(order, ["regular", "light stranger", "newcomer", "heavy stranger"]);
        assert_eq!((l.working(), l.waiting()), (0, 0));
    }

    #[test]
    fn equals_go_in_the_order_they_came() {
        let mut l = Line::new(0.5);
        l.force();
        (0..50).for_each(|i| l.wait(10.0, Lane::Stranger, 100.0, i));
        l.leave();
        let order: Vec<i32> = core::iter::from_fn(|| l.call().inspect(|_| l.leave())).collect();
        assert!(order.is_sorted() && order.len() == 50);
    }
}
