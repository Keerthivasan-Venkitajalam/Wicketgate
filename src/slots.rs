//! Sends the site no more requests at once than it can work on.
//!
//! The rest line up here, where the light and the trusted can go first. In the site's own
//! queue they could not, and everything would look equally slow.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use crate::gate::{LIGHT_MS, Lane};

struct Waiting {
    /// Milliseconds since the start; the earliest goes first.
    due: f64,
    call: oneshot::Sender<()>,
}

impl PartialEq for Waiting {
    fn eq(&self, other: &Self) -> bool {
        self.due == other.due
    }
}
impl Eq for Waiting {}
impl PartialOrd for Waiting {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Waiting {
    fn cmp(&self, other: &Self) -> Ordering {
        other.due.total_cmp(&self.due)
    }
}

struct Inner {
    working: u32,
    line: BinaryHeap<Waiting>,
}

pub struct Slots {
    size: u32,
    start: Instant,
    inner: Mutex<Inner>,
}

/// Permission to use the site. Given back when dropped.
pub struct Slot {
    slots: Arc<Slots>,
    /// How many requests, this one included, were being worked on at the start.
    pub company: u32,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.slots.release();
    }
}

impl Slots {
    pub fn new(capacity: f64) -> Self {
        Self { size: (capacity.ceil() as u32).max(1), start: Instant::now(), inner: Mutex::new(Inner { working: 0, line: BinaryHeap::new() }) }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn working(&self) -> u32 {
        self.lock().working
    }

    /// Takes a slot at once, whether or not one is free.
    pub fn force(self: &Arc<Self>) -> Slot {
        let mut inner = self.lock();
        inner.working += 1;
        Slot { slots: self.clone(), company: inner.working }
    }

    pub async fn enter(self: &Arc<Self>, lane: Lane, cost_ms: f64) -> Slot {
        let mut called = {
            let mut inner = self.lock();
            if cost_ms <= LIGHT_MS || inner.working < self.size {
                inner.working += 1;
                return Slot { slots: self.clone(), company: inner.working };
            }
            let (call, called) = oneshot::channel();
            // Dear requests from unknown visitors can wait longest; nobody waits for ever,
            // because everyone who comes later is due later.
            let due = self.start.elapsed().as_secs_f64() * 1000.0 + cost_ms * urgency(lane);
            inner.line.push(Waiting { due, call });
            Ticket { slots: self.clone(), called: Some(called) }
        };
        called.wait().await;
        Slot { slots: self.clone(), company: self.working() }
    }

    fn release(&self) {
        let mut inner = self.lock();
        inner.working = inner.working.saturating_sub(1);
        while inner.working < self.size {
            let Some(next) = inner.line.pop() else { break };
            // Those who left in the meantime do not answer.
            if next.call.send(()).is_ok() {
                inner.working += 1;
            }
        }
    }
}

fn urgency(lane: Lane) -> f64 {
    match lane {
        Lane::Open | Lane::Regular => 1.0,
        Lane::Newcomer => 2.0,
        Lane::Search | Lane::Assistant => 3.0,
        Lane::Stranger => 4.0,
        Lane::Collector | Lane::Impostor => 8.0,
    }
}

/// A place in the line. If the visitor leaves just as their slot comes up, it passes on.
struct Ticket {
    slots: Arc<Slots>,
    called: Option<oneshot::Receiver<()>>,
}

impl Ticket {
    async fn wait(&mut self) {
        if let Some(c) = &mut self.called {
            let _ = c.await;
        }
        self.called = None;
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if let Some(mut c) = self.called.take() {
            c.close();
            if c.try_recv().is_ok() {
                self.slots.release();
            }
        }
    }
}

/// How long one request may hold its slot. Pages that wait for something else, such as
/// long polling, must not keep everyone out.
pub fn hold(cost_ms: f64) -> Duration {
    Duration::from_secs_f64((cost_ms * 3.0 / 1000.0).clamp(1.0, 8.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn the_light_and_the_trusted_go_first() {
        let s = Arc::new(Slots::new(1.0));
        let first = s.enter(Lane::Stranger, 500.0).await;
        let order = Arc::new(Mutex::new(Vec::new()));
        for (name, lane, cost) in [
            ("heavy stranger", Lane::Stranger, 1500.0),
            ("light stranger", Lane::Stranger, 60.0),
            ("regular", Lane::Regular, 100.0),
            ("newcomer", Lane::Newcomer, 400.0),
        ] {
            let (s, order) = (s.clone(), order.clone());
            tokio::spawn(async move {
                let _slot = s.enter(lane, cost).await;
                order.lock().unwrap().push(name);
            });
            settle().await;
        }
        assert!(order.lock().unwrap().is_empty());
        // Below the threshold there is no line.
        drop(s.enter(Lane::Stranger, 2.0).await);
        drop(first);
        settle().await;
        assert_eq!(*order.lock().unwrap(), ["regular", "light stranger", "newcomer", "heavy stranger"]);
        assert_eq!(s.working(), 0);
    }

    #[tokio::test]
    async fn leaving_never_loses_a_slot() {
        let s = Arc::new(Slots::new(2.0));
        let (a, b) = (s.enter(Lane::Regular, 100.0).await, s.enter(Lane::Regular, 100.0).await);
        let waiting: Vec<_> = (0..10)
            .map(|_| {
                let s = s.clone();
                tokio::spawn(async move {
                    let _slot = s.enter(Lane::Stranger, 100.0).await;
                    std::future::pending::<()>().await;
                })
            })
            .collect();
        settle().await;
        drop((a, b));
        // Some have been called and not yet noticed, some hold a slot, some still wait.
        for w in &waiting {
            w.abort();
            tokio::task::yield_now().await;
        }
        settle().await;
        assert_eq!(s.working(), 0);
        drop(s.enter(Lane::Regular, 100.0).await);
        assert_eq!(s.working(), 0);
    }
}
