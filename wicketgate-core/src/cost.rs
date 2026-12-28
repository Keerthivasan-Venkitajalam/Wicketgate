//! Learns what each kind of page costs the origin.
//!
//! A forge with 1.5 million commits has millions of URLs but only a dozen kinds of page.
//! Paths are folded into shapes (`/*/*/commit/#`) and each shape keeps an estimate of the
//! origin time one request takes. Nothing has to be configured.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Reverse;

/// Assumed cost of a page nothing is known about yet.
pub const UNKNOWN_MS: f64 = 50.0;
/// Extra cost per megabyte sent, so streamed archives are not taken for cheap pages.
const MS_PER_MB: f64 = 8.0;
const MAX_LITERALS: usize = 12;
const MAX_DEPTH: usize = 7;
const MAX_NODES: usize = 20_000;
/// How many nodes one estimate may visit while looking for a similar page.
const SEARCH_STEPS: u32 = 96;

type Id = usize;

#[derive(Default)]
struct Node {
    /// At most a dozen. In order of name, so that ties are always settled the same way.
    children: BTreeMap<Box<str>, Id>,
    /// Stands for every child not worth naming, once there are too many to name.
    star: Option<Id>,
    /// Requests that passed through this node.
    through: u64,
    /// Requests that ended here, with their estimated and summed cost.
    hits: u64,
    estimate: f64,
    /// The estimate rests on at least one real measurement.
    measured: bool,
    total_ms: f64,
    anonymous_ms: f64,
}

/// What each kind of page costs, learned from the requests that finished.
pub struct CostModel {
    nodes: Vec<Node>,
    free: Vec<Id>,
}

/// One row of "what is expensive on this site".
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub label: String,
    pub hits: u64,
    /// Best knowledge of one request's cost.
    pub each_ms: f64,
    /// Whether that was ever measured on an uncrowded site.
    pub measured: bool,
    pub total_ms: f64,
    pub anonymous_ms: f64,
}

impl Default for CostModel {
    fn default() -> Self {
        Self { nodes: vec![Node::default()], free: Vec::new() }
    }
}

/// Works out the origin time one request really used, and whether that is measured or guessed.
///
/// When more requests run than the origin has capacity for, the elapsed time is mostly
/// waiting. A guess is all that is left then: every page looks about equally slow.
pub fn service_time(elapsed_ms: f64, bytes: u64, in_flight: f64, capacity: f64) -> Sample {
    let crowding = (in_flight / capacity).max(1.0);
    Sample { ms: elapsed_ms / crowding + bytes as f64 / 1_048_576.0 * MS_PER_MB, measured: crowding <= 1.0 }
}

/// What one finished request cost.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub ms: f64,
    /// Taken while the origin was not crowded.
    pub measured: bool,
}

impl Sample {
    pub fn measured(ms: f64) -> Self {
        Self { ms, measured: true }
    }
}

/// Segments that identify one thing rather than a kind of thing.
fn is_identifier(seg: &str) -> bool {
    let bytes = seg.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let digits = bytes.iter().filter(|b| b.is_ascii_digit()).count();
    let hex = bytes.iter().all(|b| b.is_ascii_hexdigit() || *b == b'-');
    digits == bytes.len()
        || (hex && bytes.len() >= 7 && digits > 0)
        || (bytes.len() >= 20 && digits >= 3 && bytes.iter().all(|b| b.is_ascii_alphanumeric() || b"-_=".contains(b)))
        // Dates and versions: 2026-12-23, v1.2.3.
        || (digits >= 2 && digits * 2 >= bytes.len() && bytes.iter().all(|b| b.is_ascii_digit() || b"-.v_".contains(b)))
}

/// `/linux/commit/?id=a1b2` becomes `linux`, `commit`, `?id`.
fn tokens(path: &str, query: Option<&str>) -> Vec<Box<str>> {
    let mut out: Vec<Box<str>> = Vec::with_capacity(6);
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        if out.len() == MAX_DEPTH {
            out.push("…".into());
            break;
        }
        let (stem, ext) = seg.split_once('.').unwrap_or((seg, ""));
        if is_identifier(seg) {
            out.push("#".into());
        } else if !ext.is_empty() && ext.len() <= 8 && is_identifier(stem) {
            // 3f2a9c1.tar.gz and 3f2a9c1.zip are different work.
            out.push(format!("#.{ext}").into());
        } else if seg.len() > 48 {
            out.push("*".into());
        } else {
            out.push(seg.into());
        }
    }
    if let Some(q) = query.filter(|q| !q.is_empty()) {
        // Parameter names say what kind of page it is; their values say which one.
        let mut keys: Vec<&str> = q.split('&').filter_map(|kv| kv.split('=').next()).filter(|k| !k.is_empty() && k.len() <= 24).collect();
        keys.sort_unstable();
        keys.dedup();
        keys.truncate(4);
        if !keys.is_empty() {
            out.push(format!("?{}", keys.join("&")).into());
        }
    }
    out
}

impl CostModel {
    /// Expected origin milliseconds for a request, from the most similar pages seen so far.
    pub fn estimate(&self, path: &str, query: Option<&str>) -> f64 {
        let t = tokens(path, query);
        let mut steps = SEARCH_STEPS;
        let (cost, _) = self.search(0, &t, 0, &mut steps);
        cost.unwrap_or(UNKNOWN_MS)
    }

    /// Returns the best estimate below `id` and how many segments it matched.
    fn search(&self, id: Id, rest: &[Box<str>], depth: usize, steps: &mut u32) -> (Option<f64>, usize) {
        let node = &self.nodes[id];
        let Some((head, tail)) = rest.split_first() else {
            return if node.hits > 0 { (Some(node.estimate), depth + 1) } else { (None, 0) };
        };
        if *steps == 0 {
            return (None, 0);
        }
        *steps -= 1;
        let full = depth + rest.len() + 1;
        let mut best = (None, 0);
        for next in node.children.get(head).into_iter().chain(node.star.iter()) {
            let found = self.search(*next, tail, depth + 1, steps);
            if found.1 > best.1 {
                best = found;
            }
            if best.1 == full {
                return best;
            }
        }
        // Never seen here, but /other/repo/blame/x says a lot about /this/repo/blame/y.
        let mut siblings: Vec<&Id> = node.children.values().collect();
        siblings.sort_by_key(|c| Reverse(self.nodes[**c].through));
        for next in siblings.into_iter().take(6) {
            let found = self.search(*next, tail, depth + 1, steps);
            if found.1 > best.1 {
                best = found;
            }
            if best.1 == full {
                break;
            }
        }
        best
    }

    /// Records what a finished request cost.
    pub fn learn(&mut self, path: &str, query: Option<&str>, sample: Sample, anonymous: bool) {
        let ms = sample.ms;
        let mut id = 0;
        self.nodes[0].through += 1;
        for tok in tokens(path, query) {
            id = self.step(id, tok);
            self.nodes[id].through += 1;
        }
        let n = &mut self.nodes[id];
        // Quick to believe a page is cheap, slow to believe it is expensive: a slow moment
        // must not make an ordinary page look heavy.
        if n.hits == 0 || (sample.measured && !n.measured) {
            n.estimate = ms;
            n.measured = sample.measured;
        } else if sample.measured || !n.measured || ms < n.estimate {
            let weight = if ms < n.estimate { 0.3 } else { 0.08 };
            n.estimate += weight * (ms - n.estimate);
        }
        n.hits += 1;
        n.total_ms += ms;
        if anonymous {
            n.anonymous_ms += ms;
        }
    }

    fn step(&mut self, id: Id, tok: Box<str>) -> Id {
        if let Some(&c) = self.nodes[id].children.get(&tok) {
            return c;
        }
        if let Some(star) = self.nodes[id].star {
            return star;
        }
        let full = self.nodes.len() - self.free.len() >= MAX_NODES;
        if !full && self.nodes[id].children.len() < MAX_LITERALS {
            let c = self.add();
            self.nodes[id].children.insert(tok, c);
            return c;
        }
        self.fold(id)
    }

    /// Too many children to name: keep the busy ones, merge the rest into `*`.
    fn fold(&mut self, id: Id) -> Id {
        let keep_from = self.nodes[id].through / 10;
        let children = core::mem::take(&mut self.nodes[id].children);
        let star = self.add();
        for (tok, c) in children {
            // Identifiers and parameters are already folded, so they stay apart.
            if self.nodes[c].through > keep_from.max(3) || tok.starts_with('?') || tok.starts_with('#') {
                self.nodes[id].children.insert(tok, c);
            } else {
                self.merge(star, c);
            }
        }
        self.nodes[id].star = Some(star);
        star
    }

    fn merge(&mut self, into: Id, from: Id) {
        let old = core::mem::take(&mut self.nodes[from]);
        self.free.push(from);
        let n = &mut self.nodes[into];
        if old.hits > 0 {
            let all = (n.hits + old.hits) as f64;
            // A measurement is worth more than any number of guesses.
            n.estimate = match (n.measured, old.measured) {
                (true, false) => n.estimate,
                (false, true) => old.estimate,
                _ => (n.estimate * n.hits as f64 + old.estimate * old.hits as f64) / all,
            };
            n.measured |= old.measured;
        }
        n.hits += old.hits;
        n.through += old.through;
        n.total_ms += old.total_ms;
        n.anonymous_ms += old.anonymous_ms;
        for (tok, c) in old.children {
            let target = self.step(into, tok);
            self.merge(target, c);
        }
        if let Some(c) = old.star {
            let target = match self.nodes[into].star {
                Some(s) => s,
                None => self.fold(into),
            };
            self.merge(target, c);
        }
    }

    fn add(&mut self) -> Id {
        if let Some(id) = self.free.pop() {
            return id;
        }
        self.nodes.push(Node::default());
        self.nodes.len() - 1
    }

    /// The shapes that used the most origin time, most expensive first.
    pub fn top(&self, n: usize) -> Vec<Shape> {
        let mut out = Vec::new();
        self.collect(0, String::new(), &mut out);
        let mut out = generalise(out);
        out.sort_by(|a, b| b.total_ms.total_cmp(&a.total_ms));
        out.truncate(n);
        out
    }

    fn collect(&self, id: Id, label: String, out: &mut Vec<Shape>) {
        let node = &self.nodes[id];
        if node.hits > 0 {
            out.push(Shape {
                label: if label.is_empty() { "/".into() } else { label.clone() },
                hits: node.hits,
                each_ms: node.estimate,
                measured: node.measured,
                total_ms: node.total_ms,
                anonymous_ms: node.anonymous_ms,
            });
        }
        for (tok, c) in &node.children {
            let sep = if tok.starts_with('?') { "" } else { "/" };
            self.collect(*c, format!("{label}{sep}{tok}"), out);
        }
        if let Some(c) = node.star {
            self.collect(c, format!("{label}/*"), out);
        }
    }

    #[cfg(test)]
    fn size(&self) -> usize {
        self.nodes.len() - self.free.len()
    }
}

/// `/ada/x/commit/#`, `/bob/x/commit/#` and `/eve/x/commit/#` are one kind of page to a reader.
fn generalise(rows: Vec<Shape>) -> Vec<Shape> {
    let mut rows: Vec<(Vec<String>, Shape)> = rows.into_iter().map(|s| (s.label.split('/').map(String::from).collect(), s)).collect();
    for at in 1..=MAX_DEPTH {
        let mut groups: BTreeMap<Vec<String>, Vec<usize>> = BTreeMap::new();
        for (i, (parts, _)) in rows.iter().enumerate() {
            // The last part names the page itself, unless its parent is already "any".
            let replaceable = parts.len() > at + 1 || (parts.len() == at + 1 && at > 1 && (parts[at - 1] == "*" || parts[at] == "*"));
            if replaceable && !parts[at].starts_with('#') {
                let mut key = parts.clone();
                key[at] = "*".into();
                groups.entry(key).or_default().push(i);
            }
        }
        let mut merged: BTreeMap<Vec<String>, Shape> = BTreeMap::new();
        let mut gone = vec![false; rows.len()];
        let kinds: Vec<Vec<String>> = rows.iter().map(|r| r.0.clone()).collect();
        // Three of a kind make a kind; after that every further one belongs to it.
        for (key, members) in groups.into_iter().filter(|(k, m)| m.len() >= 3 || (m.len() > 1 && kinds.contains(k))) {
            let mut all = Shape { label: key.join("/"), hits: 0, each_ms: 0.0, measured: false, total_ms: 0.0, anonymous_ms: 0.0 };
            let mut weight = 0.0;
            for i in members {
                gone[i] = true;
                let row = &rows[i].1;
                // Guesses count only where there is nothing better.
                if row.measured && !all.measured {
                    (all.each_ms, all.measured, weight) = (0.0, true, 0.0);
                }
                if row.measured == all.measured {
                    all.each_ms += row.each_ms * row.hits as f64;
                    weight += row.hits as f64;
                }
                all.hits += rows[i].1.hits;
                all.total_ms += rows[i].1.total_ms;
                all.anonymous_ms += rows[i].1.anonymous_ms;
            }
            all.each_ms /= weight.max(1.0);
            merged.insert(key, all);
        }
        rows = rows.into_iter().zip(gone).filter(|(_, g)| !g).map(|(r, _)| r).chain(merged).collect();
    }
    rows.into_iter().map(|r| r.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_folded_and_words_are_not() {
        for id in ["a1b2c3d", "12345", "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432", "550e8400-e29b-41d4-a716-446655440000", "2026-12-23", "v1.2.3"] {
            assert!(is_identifier(id), "{id}");
        }
        for word in ["blame", "facade", "decade", "archive", "about-us", "index.html", "v2", "python3"] {
            assert!(!is_identifier(word), "{word}");
        }
    }

    #[test]
    fn query_values_do_not_make_new_shapes() {
        assert_eq!(tokens("/linux/commit/", Some("id=aaa&h=main")), tokens("/linux/commit", Some("h=x&id=bbb")));
        assert_ne!(tokens("/search", Some("q=a")), tokens("/search", None));
        assert_eq!(tokens("/a/880e43ed5da9a60f.tar.gz", None), tokens("/a/1234567.tar.gz", None));
        assert_eq!(&*tokens("/src/main.rs", None)[1], "main.rs");
    }

    #[test]
    fn a_page_never_seen_is_judged_by_its_siblings() {
        let mut m = CostModel::default();
        for i in 0..5 {
            m.learn(&format!("/alice/repo{i}/blame/abc123{i}/main.rs"), None, Sample::measured(400.0), true);
            m.learn(&format!("/alice/repo{i}"), None, Sample::measured(20.0), true);
        }
        let blame = m.estimate("/bob/other/blame/fff9999/lib.rs", None);
        let repo = m.estimate("/bob/other", None);
        assert!((blame - 400.0).abs() < 1.0, "{blame}");
        assert!((repo - 20.0).abs() < 1.0, "{repo}");
        assert_eq!(m.estimate("/a/b/c/d/e/f", Some("zz=1")), UNKNOWN_MS);
    }

    #[test]
    fn a_large_forge_folds_into_a_few_shapes() {
        let mut m = CostModel::default();
        for i in 0..3000u32 {
            let (owner, repo) = (i % 60, i % 211);
            m.learn(&format!("/o{owner}x/r{repo}y/commit/{:040x}", u64::from(i) * 7919 + 1_000_000_007), None, Sample::measured(300.0), true);
            m.learn(&format!("/o{owner}x/r{repo}y"), None, Sample::measured(30.0), false);
        }
        assert!(m.size() < 400, "{} nodes", m.size());
        let top = m.top(3);
        assert_eq!(top[0].label, "/*/*/commit/#");
        assert!((m.estimate("/new/thing/commit/0123456789abcdef", None) - 300.0).abs() < 1.0);
        assert!((m.estimate("/new/thing", None) - 30.0).abs() < 1.0);
    }

    #[test]
    fn the_summary_groups_pages_of_one_kind() {
        let mut m = CostModel::default();
        for owner in ["ada", "bob", "eve"] {
            for repo in ["x", "y", "z"] {
                m.learn(&format!("/{owner}/{repo}/commit/abc1234"), None, Sample::measured(100.0), true);
                m.learn(&format!("/{owner}/{repo}"), None, Sample::measured(10.0), false);
            }
        }
        for page in ["about", "contact", "terms", "help"] {
            m.learn(&format!("/{page}"), None, Sample::measured(1.0), false);
        }
        let labels: Vec<_> = m.top(9).into_iter().map(|s| (s.label, s.hits)).collect();
        assert_eq!(labels[..2], [("/*/*/commit/#".into(), 9), ("/*/*".into(), 9)]);
        assert_eq!(labels.len(), 6, "{labels:?}");
    }

    #[test]
    fn hostile_urls_cannot_grow_the_model_without_bound() {
        let mut m = CostModel::default();
        for i in 0..60_000u64 {
            let x = i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let w = |s: u32| -> String { (0..6).map(|k| char::from(b'g' + ((x >> (s + k * 4)) & 15) as u8)).collect() };
            m.learn(&format!("/{}/{}/{}/{}", w(0), w(8), w(16), w(24)), Some(&format!("{}=1", w(32))), Sample::measured(5.0), true);
        }
        assert!(m.size() <= MAX_NODES + 16, "{}", m.size());
    }

    #[test]
    fn a_slow_moment_does_not_make_a_page_look_heavy() {
        let mut m = CostModel::default();
        for _ in 0..50 {
            m.learn("/about", None, Sample::measured(10.0), false);
        }
        m.learn("/about", None, Sample::measured(3000.0), false);
        for _ in 0..10 {
            m.learn("/about", None, Sample::measured(10.0), false);
        }
        assert!(m.estimate("/about", None) < 25.0);
    }

    #[test]
    fn crowding_is_not_counted_as_work() {
        // Eight requests sharing two cores each take four times as long.
        let crowded = service_time(400.0, 0, 8.0, 2.0);
        assert!((crowded.ms - 100.0).abs() < 1e-9 && !crowded.measured);
        let alone = service_time(100.0, 0, 1.0, 2.0);
        assert!((alone.ms - 100.0).abs() < 1e-9 && alone.measured);
        assert!(service_time(5.0, 100 * 1_048_576, 1.0, 2.0).ms > 700.0);
    }

    #[test]
    fn one_measurement_replaces_all_guesses() {
        let mut m = CostModel::default();
        for _ in 0..100 {
            m.learn("/home", None, Sample { ms: 160.0, measured: false }, true);
        }
        m.learn("/home", None, Sample::measured(25.0), true);
        assert!((m.estimate("/home", None) - 25.0).abs() < 1e-9);
        for _ in 0..100 {
            m.learn("/home", None, Sample { ms: 160.0, measured: false }, true);
        }
        assert!((m.estimate("/home", None) - 25.0).abs() < 1e-9, "the next rush does not undo it");
    }
}
