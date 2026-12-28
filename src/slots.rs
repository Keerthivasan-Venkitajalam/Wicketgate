//! Holds requests back until it is their turn. The order is `wicketgate_core::line`'s business;
//! this is the part that waits.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;
use wicketgate_core::line::{Line, hold_ms};

use crate::gate::Lane;

pub struct Slots {
    start: Instant,
    line: Mutex<Line<oneshot::Sender<()>>>,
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
        Self { start: Instant::now(), line: Mutex::new(Line::new(capacity)) }
    }

    fn lock(&self) -> MutexGuard<'_, Line<oneshot::Sender<()>>> {
        self.line.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn working(&self) -> u32 {
        self.lock().working()
    }

    /// Takes a slot at once, whether or not one is free.
    pub fn force(self: &Arc<Self>) -> Slot {
        let company = self.lock().force();
        Slot { slots: self.clone(), company }
    }

    pub async fn enter(self: &Arc<Self>, lane: Lane, cost_ms: f64) -> Slot {
        let mut called = {
            let mut line = self.lock();
            if let Some(company) = line.enter(cost_ms) {
                return Slot { slots: self.clone(), company };
            }
            let (call, called) = oneshot::channel();
            line.wait(self.start.elapsed().as_secs_f64() * 1000.0, lane, cost_ms, call);
            Ticket { slots: self.clone(), called: Some(called) }
        };
        called.wait().await;
        Slot { slots: self.clone(), company: self.working() }
    }

    fn release(&self) {
        let mut line = self.lock();
        line.leave();
        while let Some(call) = line.call() {
            // Those who left in the meantime do not answer.
            if call.send(()).is_err() {
                line.leave();
            }
        }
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

/// How long one request may hold its slot.
pub fn hold(cost_ms: f64) -> Duration {
    Duration::from_secs_f64(hold_ms(cost_ms) / 1000.0)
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
