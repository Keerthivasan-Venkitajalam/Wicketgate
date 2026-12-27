//! A small site, a crawler swarm and a few people, on a clock that only moves when told to.
//!
//! This follows `src/demo.rs`, `src/slots.rs` and the visitor part of `src/engine.rs` step by
//! step. The decisions come from `crate::gate` and the costs from `crate::cost`, which are the
//! proxy's own files.

use crate::cost::{CostModel, service_time};
use crate::gate::{Gate, LIGHT_MS, Lane, Limits, Request, Verdict};

const WORKERS: usize = 2;
/// People give up after this long, crawlers a little sooner.
const PATIENCE_MS: u64 = 15_000;
const CRAWLER_PATIENCE_MS: u64 = 10_000;
const RIPE_S: u64 = 4;
const SETTLED_S: u64 = 60;

#[derive(Clone, Copy)]
pub struct Crowd {
    pub people: usize,
    pub crawlers_per_s: f64,
    /// One crawler in this many keeps cookies and comes back when told to. 0 for none.
    pub patient_one_in: u64,
}

impl Default for Crowd {
    fn default() -> Self {
        Self { people: 8, crawlers_per_s: 12.0, patient_one_in: 6 }
    }
}

struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn repo(&mut self) -> String {
        const OWNERS: [&str; 6] = ["ada", "grace", "linus", "margaret", "dennis", "barbara"];
        const REPOS: [&str; 7] = ["compiler", "kernel", "atlas", "weather", "notes", "tiny-http", "orbit"];
        format!("/{}/{}", OWNERS[self.below(6) as usize], REPOS[self.below(7) as usize])
    }
    fn heavy(&mut self) -> String {
        let (repo, hash) = (self.repo(), format!("{:016x}{:016x}", self.next(), self.next()));
        match self.below(20) {
            0..=11 => format!("{repo}/commit/{hash}"),
            12..=16 => format!("{repo}/blame/{hash}/src/main.rs"),
            _ => format!("{repo}/archive/{hash}.tar.gz"),
        }
    }
    fn light(&mut self) -> String {
        match self.below(10) {
            0..=2 => "/".into(),
            3..=7 => self.repo(),
            _ => format!("{}/commit/{:016x}{:016x}", self.repo(), self.next(), self.next()),
        }
    }
}

fn cost_of(path: &str) -> u64 {
    if path.starts_with("/assets/") {
        0
    } else if path.contains("/archive/") {
        1500
    } else if path.contains("/blame/") {
        500
    } else if path.contains("/commit/") {
        350
    } else if path == "/" {
        25
    } else {
        60
    }
}

/// From `src/slots.rs`, which needs Tokio and cannot come along.
fn urgency(lane: Lane) -> f64 {
    match lane {
        Lane::Open | Lane::Regular => 1.0,
        Lane::Newcomer => 2.0,
        Lane::Search | Lane::Assistant => 3.0,
        Lane::Stranger => 4.0,
        Lane::Collector | Lane::Impostor => 8.0,
    }
}

/// How long one request may hold its slot, also from `src/slots.rs`.
fn hold_ms(cost_ms: f64) -> u64 {
    (cost_ms * 3.0).clamp(1000.0, 8000.0) as u64
}

#[derive(Clone, Copy, PartialEq)]
enum Who {
    Person(usize),
    Crawler {
        patient: bool,
    },
    /// A bot that gives its name, in the lane its proof puts it in.
    Bot(Lane),
}

#[derive(Clone, Copy)]
struct Token {
    pass: bool,
    id: u64,
    issued_s: u64,
}

/// What a client is doing.
#[derive(Clone, Copy, PartialEq)]
enum Doing {
    /// Reading, or not here yet.
    Away(u64),
    Asking,
    /// Looking at the waiting page.
    Told(u64),
    Gone,
}

struct Client {
    id: u32,
    who: Who,
    path: String,
    token: Option<Token>,
    doing: Doing,
    clicked: u64,
    gives_up: u64,
    pages_left: u64,
    /// Fetching the stylesheet or the logo of the page before.
    asset: u8,
    waited: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// In the gate's line, due at.
    Line(f64),
    /// At the site, waiting for a worker.
    Queue,
    Work(u64),
}

/// One admitted request.
struct Job {
    client: u32,
    path: String,
    lane: Lane,
    expected_ms: f64,
    admitted: bool,
    place: Place,
    begun: u64,
    company: u32,
    holding: bool,
    order: u64,
}

#[derive(Clone, Copy)]
enum Reply {
    Page,
    Wait(u32),
    Nothing,
}

#[derive(Default)]
struct Tally {
    pages: Vec<(u64, f32)>,
    gave_up: u32,
    waited: u32,
    crawlers_asked: u32,
    crawlers_got: u32,
    busy_ms: u64,
    since: u64,
}

pub struct World {
    now: u64,
    pub crowd: Crowd,
    protect: bool,
    /// Whether anybody new comes.
    open: bool,
    swarm: Dice,
    people: Dice,
    due: f64,
    bot_due: u64,
    bot_turn: u32,
    next_id: u32,
    order: u64,
    clients: Vec<Client>,
    jobs: Vec<Job>,
    gate: Gate,
    costs: CostModel,
    backlog_ms: f64,
    working: u32,
    tally: Tally,
    ended: Vec<(u32, u8, bool)>,
}

impl World {
    fn new(protect: bool, crowd: Crowd) -> Self {
        let limits = Limits { capacity: WORKERS as f64, ..Limits::default() };
        let mut w = Self {
            now: 0,
            crowd,
            protect: false,
            open: false,
            swarm: Dice(0),
            people: Dice(0),
            due: 0.0,
            bot_due: 0,
            bot_turn: 0,
            next_id: 0,
            order: 0,
            clients: Vec::new(),
            jobs: Vec::new(),
            gate: Gate::new(limits, 0.0),
            costs: CostModel::default(),
            backlog_ms: 0.0,
            working: 0,
            tally: Tally::default(),
            ended: Vec::new(),
        };
        w.protect = protect;
        w
    }

    /// Like the program's own demo: watch for a while, let the site recover, then begin.
    pub fn after_a_look(seed: u64, protect: bool, crowd: Crowd) -> Self {
        let mut w = Self::new(false, crowd);
        w.begin(seed ^ 0x5EED);
        w.advance(20_000);
        w.pause();
        w.protect = protect;
        w.begin(seed);
        w
    }

    fn begin(&mut self, seed: u64) {
        (self.swarm, self.people) = (Dice(seed), Dice(seed.rotate_left(17) ^ 0xA5A5));
        self.open = true;
        self.due = self.now as f64;
        (self.bot_due, self.bot_turn) = (self.now, 0);
        self.tally = Tally { since: self.now, ..Tally::default() };
        for n in 0..self.crowd.people {
            // The swarm arrives first.
            let at = self.now + 2000 + 400 * n as u64;
            self.add(Who::Person(n), String::new(), Doing::Away(at));
        }
    }

    fn pause(&mut self) {
        self.open = false;
        for i in 0..self.clients.len() {
            if matches!(self.clients[i].who, Who::Person(_)) {
                let id = self.clients[i].id;
                self.cancel(id);
                self.clients[i].doing = Doing::Gone;
            }
        }
        self.advance(11_000);
    }

    fn add(&mut self, who: Who, path: String, doing: Doing) -> usize {
        self.next_id += 1;
        let limit = if matches!(who, Who::Person(_)) { PATIENCE_MS } else { CRAWLER_PATIENCE_MS };
        self.clients.push(Client {
            id: self.next_id,
            who,
            path,
            token: None,
            doing,
            clicked: self.now,
            gives_up: self.now + limit,
            pages_left: 0,
            asset: 0,
            waited: false,
        });
        self.clients.len() - 1
    }

    pub fn advance(&mut self, ms: u64) {
        let end = self.now + ms;
        while self.now < end {
            self.now = self.next_event().clamp(self.now + 1, end);
            self.tick();
        }
    }

    /// When something happens next, so the time in between can be skipped.
    fn next_event(&self) -> u64 {
        let clients = self.clients.iter().map(|c| match c.doing {
            Doing::Asking => c.gives_up,
            Doing::Told(until) => until.min(c.gives_up),
            Doing::Away(until) if self.open => until,
            _ => u64::MAX,
        });
        let jobs = self.jobs.iter().map(|j| {
            let done = match j.place {
                Place::Work(since) => since + cost_of(&j.path),
                Place::Queue if cost_of(&j.path) == 0 => 0,
                _ => u64::MAX,
            };
            if j.holding { done.min(j.begun + hold_ms(j.expected_ms)) } else { done }
        });
        let new =
            if self.open { self.bot_due.min(if self.crowd.crawlers_per_s > 0.0 { self.due.ceil() as u64 } else { u64::MAX }) } else { u64::MAX };
        clients.chain(jobs).min().unwrap_or(u64::MAX).min(new)
    }

    fn tick(&mut self) {
        if self.open {
            self.arrivals();
        }
        // People and crawlers who have had enough.
        for i in 0..self.clients.len() {
            let c = &self.clients[i];
            match c.doing {
                Doing::Asking if self.now >= c.gives_up => {
                    let id = c.id;
                    self.cancel(id);
                    self.answer(i, Reply::Nothing);
                }
                Doing::Told(_) if self.now >= c.gives_up => self.answer(i, Reply::Nothing),
                Doing::Told(until) if self.now >= until => self.ask(i),
                Doing::Away(until) if self.now >= until && self.open => self.click(i),
                _ => {}
            }
        }
        self.work();
        self.clients.retain(|c| c.doing != Doing::Gone);
    }

    fn arrivals(&mut self) {
        while self.crowd.crawlers_per_s > 0.0 && self.due <= self.now as f64 {
            self.due += 1000.0 / self.crowd.crawlers_per_s;
            let path = self.swarm.heavy();
            let roll = self.swarm.next();
            let patient = self.crowd.patient_one_in > 0 && roll.is_multiple_of(self.crowd.patient_one_in);
            self.tally.crawlers_asked += 1;
            let i = self.add(Who::Crawler { patient }, path, Doing::Asking);
            self.ask(i);
        }
        if self.crowd.crawlers_per_s <= 0.0 {
            self.due = self.now as f64;
        }
        if self.now >= self.bot_due {
            self.bot_due += 600;
            let lane = [Lane::Search, Lane::Collector, Lane::Collector, Lane::Impostor][self.bot_turn as usize % 4];
            self.bot_turn += 1;
            let path = self.people.light();
            let i = self.add(Who::Bot(lane), path, Doing::Asking);
            self.ask(i);
        }
    }

    /// Someone opens the next page, or someone new sits down.
    fn click(&mut self, i: usize) {
        if self.clients[i].pages_left == 0 {
            self.clients[i].token = None;
            self.clients[i].pages_left = 3 + self.people.below(4);
        }
        let path = self.people.light();
        let c = &mut self.clients[i];
        c.path = path;
        c.pages_left -= 1;
        (c.clicked, c.gives_up) = (self.now, self.now + PATIENCE_MS);
        (c.asset, c.waited) = (0, false);
        self.ask(i);
    }

    /// `Engine::arrive`, without bots by name, passwords, decoys and signatures.
    fn ask(&mut self, i: usize) {
        let (now, unix) = (self.now as f64 / 1000.0, self.now / 1000);
        let c = &self.clients[i];
        let (id, who, token, page) = (c.id, c.who, c.token, c.asset == 0);
        let path = if c.asset == 0 { c.path.clone() } else { ["/assets/site.css", "/assets/logo.svg"][c.asset as usize - 1].to_owned() };
        let (lane, visitor, waited_s) = match (who, token) {
            (Who::Bot(lane), _) => (lane, None, 0.0),
            (_, None) => (Lane::Stranger, None, 0.0),
            (_, Some(t)) => {
                let age = unix.saturating_sub(t.issued_s);
                let lane = match t.pass {
                    true if age >= SETTLED_S => Lane::Regular,
                    true => Lane::Newcomer,
                    false if age >= RIPE_S => Lane::Newcomer,
                    false => Lane::Stranger,
                };
                (lane, Some(t.id), if t.pass { 0.0 } else { age as f64 })
            }
        };
        let expected_ms = self.costs.estimate(&path, None);
        let verdict = self.gate.decide(&Request { now, lane, cost_ms: expected_ms, visitor, waited_s, backlog_ms: self.backlog_ms });
        let act = if self.protect { verdict } else { Verdict::Admit };

        if page && matches!(lane, Lane::Stranger | Lane::Newcomer) && self.protect && !matches!(who, Who::Bot(_)) {
            let pass = match act {
                Verdict::Admit if token.is_some_and(|t| t.pass) => None,
                Verdict::Admit if token.is_some() || self.gate.under_pressure(now) => Some(true),
                Verdict::Wait(_) if token.is_none() => Some(false),
                _ => None,
            };
            if let Some(pass) = pass {
                self.order += 1;
                self.clients[i].token = Some(Token { pass, id: visitor.unwrap_or(self.order), issued_s: unix });
            }
        }
        match act {
            Verdict::Refuse => return self.answer(i, Reply::Nothing),
            Verdict::Wait(s) => {
                let s = match token {
                    Some(t) if !t.pass && lane == Lane::Stranger => (RIPE_S.saturating_sub(unix.saturating_sub(t.issued_s)) as u32).max(1),
                    _ => s,
                };
                return self.answer(i, Reply::Wait(s));
            }
            Verdict::Admit => {}
        }
        let admitted = verdict == Verdict::Admit;
        if admitted {
            self.backlog_ms += expected_ms;
        }
        self.clients[i].doing = Doing::Asking;
        self.order += 1;
        // `Slots::enter`, or `Slots::force` while only observing.
        let at_once = !self.protect || expected_ms <= LIGHT_MS || self.working < WORKERS as u32;
        let place = if at_once { Place::Queue } else { Place::Line(self.now as f64 + expected_ms * urgency(lane)) };
        self.working += u32::from(at_once);
        self.jobs.push(Job {
            client: id,
            path,
            lane,
            expected_ms,
            admitted,
            place,
            begun: self.now,
            company: self.working,
            holding: at_once,
            order: self.order,
        });
    }

    /// The site: two workers, first come first served, and the gate's line in front of it.
    fn work(&mut self) {
        let mut n = 0;
        while n < self.jobs.len() {
            let j = &self.jobs[n];
            let done = match j.place {
                Place::Work(since) => self.now >= since + cost_of(&j.path),
                // Files on disk need no worker.
                Place::Queue => cost_of(&j.path) == 0,
                Place::Line(_) => false,
            };
            if done {
                self.finish(n);
                continue;
            }
            if j.holding && self.now >= j.begun + hold_ms(j.expected_ms) {
                self.jobs[n].holding = false;
                self.working -= 1;
            }
            n += 1;
        }
        while self.working < WORKERS as u32 {
            let next = self.jobs.iter_mut().filter_map(|j| if let Place::Line(due) = j.place { Some((due, j)) } else { None });
            let Some((_, j)) = next.min_by(|a, b| a.0.total_cmp(&b.0)) else { break };
            self.working += 1;
            self.order += 1;
            (j.place, j.begun, j.company, j.holding, j.order) = (Place::Queue, self.now, self.working, true, self.order);
        }
        let mut free = WORKERS - self.jobs.iter().filter(|j| matches!(j.place, Place::Work(_))).count();
        while free > 0 {
            let Some(j) = self.jobs.iter_mut().filter(|j| j.place == Place::Queue && cost_of(&j.path) > 0).min_by_key(|j| j.order) else { break };
            j.place = Place::Work(self.now);
            free -= 1;
        }
    }

    /// `Job::answered` and `Engine::finish`.
    fn finish(&mut self, n: usize) {
        let j = self.jobs.swap_remove(n);
        let present = self.working + u32::from(!j.holding);
        self.working -= u32::from(j.holding);
        if let Place::Work(since) = j.place {
            self.tally.busy_ms += self.now - since;
        }
        if j.admitted {
            self.backlog_ms = (self.backlog_ms - j.expected_ms).max(0.0);
        }
        let used = service_time((self.now - j.begun) as f64, 47, f64::from(j.company + present) / 2.0, WORKERS as f64);
        self.costs.learn(&j.path, None, used, matches!(j.lane, Lane::Stranger | Lane::Collector));
        if j.admitted {
            self.gate.settle(j.lane, j.expected_ms, used.ms);
        }
        if let Some(i) = self.clients.iter().position(|c| c.id == j.client) {
            self.answer(i, Reply::Page);
        }
    }

    /// The visitor hung up, so the site stops working on it.
    fn cancel(&mut self, client: u32) {
        let Some(n) = self.jobs.iter().position(|j| j.client == client) else { return };
        let j = self.jobs.swap_remove(n);
        self.working -= u32::from(j.holding);
        if let Place::Work(since) = j.place {
            self.tally.busy_ms += self.now - since;
        }
        if j.admitted {
            self.backlog_ms = (self.backlog_ms - j.expected_ms).max(0.0);
        }
    }

    fn answer(&mut self, i: usize, reply: Reply) {
        let now = self.now;
        let c = &mut self.clients[i];
        match (c.who, reply) {
            (Who::Person(_), Reply::Page) if c.asset == 0 => {
                self.tally.pages.push((now, (now - c.clicked) as f32 / 1000.0));
                self.ended.push((c.id, 0, true));
                c.asset = 1;
                self.ask(i);
            }
            (Who::Person(_), _) if c.asset > 0 => {
                c.asset += 1;
                if c.asset <= 2 {
                    return self.ask(i);
                }
                c.doing = Doing::Away(now + 1000 + self.people.below(2000));
            }
            (Who::Person(_), Reply::Wait(s)) => {
                self.tally.waited += u32::from(!c.waited);
                (c.waited, c.doing) = (true, Doing::Told(now + 1000 * u64::from(s)));
            }
            (Who::Person(_), _) => {
                self.tally.gave_up += 1;
                self.ended.push((c.id, 0, false));
                c.doing = Doing::Away(now + 1000 + self.people.below(2000));
            }
            (Who::Crawler { patient: true }, Reply::Wait(s)) => c.doing = Doing::Told(now + 1000 * u64::from(s)),
            (who, reply) => {
                let got = matches!(reply, Reply::Page);
                if matches!(who, Who::Crawler { .. }) {
                    self.tally.crawlers_got += u32::from(got);
                }
                self.ended.push((c.id, if matches!(who, Who::Bot(_)) { 2 } else { 1 }, got));
                c.doing = Doing::Gone;
            }
        }
    }

    /// Who is where. See `look` in `lib.rs`.
    pub fn look(&mut self, out: &mut Vec<f32>) {
        let mut line: Vec<(f64, u32)> = Vec::new();
        let mut queue: Vec<(u64, u32)> = Vec::new();
        for j in &self.jobs {
            match j.place {
                Place::Line(due) => line.push((due, j.client)),
                Place::Queue => queue.push((j.order, j.client)),
                Place::Work(_) => {}
            }
        }
        line.sort_by(|a, b| a.0.total_cmp(&b.0));
        queue.sort_unstable();
        for c in &self.clients {
            let who = match c.who {
                Who::Person(_) => 0.0,
                Who::Crawler { .. } => 1.0,
                Who::Bot(_) => 2.0,
            };
            let (place, n) = match c.doing {
                Doing::Told(_) => (0.0, 0),
                Doing::Asking if c.asset > 0 => (4.0, 0),
                Doing::Asking => {
                    if let Some(n) = line.iter().position(|l| l.1 == c.id) {
                        (1.0, n)
                    } else if let Some(n) = queue.iter().position(|q| q.1 == c.id) {
                        (2.0, n)
                    } else {
                        (3.0, self.jobs.iter().filter(|j| matches!(j.place, Place::Work(_)) && j.client < c.id).count())
                    }
                }
                Doing::Away(_) => (4.0, 0),
                Doing::Gone => continue,
            };
            let patience = (self.now - c.clicked) as f32 / (c.gives_up - c.clicked).max(1) as f32;
            out.extend([c.id as f32, who, place, n as f32, patience.min(1.0)]);
        }
        for (id, who, got) in self.ended.drain(..) {
            out.extend([id as f32, f32::from(who), if got { 5.0 } else { 6.0 }, 0.0, 0.0]);
        }
    }

    pub fn tally(&mut self, recent_ms: u64, out: &mut Vec<f32>) {
        let from = self.now.saturating_sub(recent_ms);
        let mut recent: Vec<f32> = self.tally.pages.iter().filter(|p| p.0 >= from).map(|p| p.1).collect();
        recent.sort_by(f32::total_cmp);
        let at = |q: f32| recent.get(((recent.len() as f32 * q) as usize).min(recent.len().saturating_sub(1))).copied().unwrap_or(f32::NAN);
        let t = &self.tally;
        let took = (self.now - t.since).max(1) as f32;
        let level = self.gate.levels(self.now as f64 / 1000.0).0;
        out.extend([
            at(0.5),
            at(0.95),
            t.pages.len() as f32,
            t.gave_up as f32,
            t.waited as f32,
            t.crawlers_asked as f32,
            t.crawlers_got as f32,
            t.busy_ms as f32 / (took * WORKERS as f32),
            level as f32,
        ]);
    }
}

/// `wicketgate demo`: half without the gate, a pause, half with it, the same crowd twice.
pub fn demo(seed: u64, seconds: u64, crowd: Crowd, out: &mut Vec<f32>) {
    let mut w = World::new(false, crowd);
    for protect in [false, true] {
        w.protect = protect;
        w.begin(seed);
        w.advance(seconds * 1000);
        w.tally(u64::MAX, out);
        w.pause();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The README has the program's own numbers, over real TCP: eight crowds, 40 seconds each,
    /// a typical page from 9.9-10.0 s to 0.25-0.40 s, 24 pages opened against 76-100. The page
    /// must tell the same story, so its middle run has to land in, or very near, that range.
    #[test]
    fn tells_the_same_story_as_the_program() {
        let mut runs = Vec::new();
        for seed in 1..=40 {
            let mut out = Vec::new();
            demo(seed, 40, Crowd::default(), &mut out);
            runs.push(out);
        }
        let middle = |k: usize| {
            let mut v: Vec<f32> = runs.iter().map(|r| r[k]).collect();
            v.sort_by(f32::total_cmp);
            (v[0], v[v.len() / 2], v[v.len() - 1])
        };
        for (name, k) in [("typical", 0), ("slow", 1), ("pages", 2), ("gave up", 3), ("waited", 4), ("asked", 5), ("got", 6), ("busy", 7)] {
            println!("{name:>8}  without {:?}  with {:?}", middle(k), middle(k + 9));
        }
        let (without, with) = (middle(0).1, middle(9).1);
        assert!((9.5..=10.5).contains(&without), "a typical page without the gate: {without}");
        assert!((0.2..=0.5).contains(&with), "a typical page with it: {with}");
        assert!((20.0..=28.0).contains(&middle(2).1));
        assert!((70.0..=105.0).contains(&middle(11).1));
        assert!(middle(7).1 > 0.97 && (0.7..=0.85).contains(&middle(16).1));
    }

    #[test]
    fn the_same_seed_tells_the_same_story_twice() {
        let run = || {
            let mut out = Vec::new();
            demo(7, 12, Crowd::default(), &mut out);
            out.truncate(8);
            out
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn nobody_waits_on_a_quiet_site() {
        let mut w = World::after_a_look(3, true, Crowd { crawlers_per_s: 0.0, ..Crowd::default() });
        w.advance(60_000);
        let mut out = Vec::new();
        w.tally(u64::MAX, &mut out);
        assert!(out[0] < 0.1 && out[3] == 0.0 && out[4] == 0.0, "{out:?}");
    }
}
