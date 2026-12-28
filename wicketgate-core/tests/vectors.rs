//! The engine has to decide exactly as version 0.1.0 did. See `vectors/README.md`.

use std::collections::HashMap;

use serde_json::Value;
use wicketgate_core::cost::{CostModel, Sample};
use wicketgate_core::engine::{Answer, Arrival, Decision, Engine, Who};
use wicketgate_core::open::is_open;
use wicketgate_core::pass::{Signer, set_cookie, split_cookies};
use wicketgate_core::{Lane, Limits, Verdict};

fn lines(text: &str) -> impl Iterator<Item = (usize, Value)> {
    text.lines().enumerate().map(|(i, l)| (i + 1, serde_json::from_str(l).unwrap()))
}

fn name(v: Verdict) -> String {
    match v {
        Verdict::Admit => "admit".into(),
        Verdict::Wait(s) => format!("wait {s}"),
        Verdict::Refuse => "refuse".into(),
    }
}

#[test]
fn costs() {
    let mut m = CostModel::default();
    let mut asked = 0;
    for (i, v) in lines(include_str!("../vectors/costs-0.1.0.jsonl")) {
        let query = v["query"].as_str();
        if let Some(path) = v["estimate"].as_str() {
            assert_eq!(m.estimate(path, query), v["ms"].as_f64().unwrap(), "line {i}: {path}");
            asked += 1;
        } else {
            let sample = Sample { ms: v["ms"].as_f64().unwrap(), measured: v["measured"] == true };
            m.learn(v["learn"].as_str().unwrap(), query, sample, v["anonymous"] == true);
        }
    }
    assert_eq!(asked, 300);
}

#[test]
fn siege() {
    let mut engine = Engine::new(Limits::default(), false, 0.0);
    let signer = Signer::new([7; 32]);
    let mut under: HashMap<u64, (Decision, String, Option<String>)> = HashMap::new();
    let mut n = 0u64;
    for (i, v) in lines(include_str!("../vectors/siege-0.1.0.jsonl")) {
        if let Some(n) = v["answered"].as_u64() {
            let (d, ..) = &under[&n];
            engine.answered(d);
            continue;
        }
        if let Some(n) = v["finish"].as_u64() {
            let (d, path, query) = under.remove(&n).unwrap();
            let answer = v["status"].as_u64().map(|status| Answer {
                status: status as u16,
                work_ms: v["work_ms"].as_f64().unwrap(),
                total_ms: 0.0,
                bytes: v["bytes"].as_u64().unwrap(),
                company: v["company"].as_f64().unwrap(),
            });
            engine.finish(&d, &path, query.as_deref(), answer.as_ref());
            continue;
        }
        let (path, query, agent) = (v["path"].as_str().unwrap(), v["query"].as_str(), v["agent"].as_str().unwrap());
        let (ip, unix_s) = (v["ip"].as_str().unwrap().parse().unwrap(), v["unix"].as_u64().unwrap());
        let who = if is_open(path, &[]) {
            Who::known(Lane::Open, "")
        } else if let Some(lane) = v["lane"].as_str() {
            Who::known(Lane::named(lane).unwrap(), "")
        } else {
            let token = v["cookie"].as_str().and_then(|c| split_cookies(c).0).and_then(|c| signer.open(c, ip, agent, unix_s));
            token.map_or_else(Who::stranger, |t| Who::holding(t, unix_s))
        };
        let a = Arrival {
            now_s: v["now"].as_f64().unwrap(),
            unix_s,
            path,
            query,
            wants_page: v["method"] == "GET" && v["html"] == true,
            protect: v["protect"] == true,
        };
        let id = || u64::from_str_radix(v["id"].as_str().expect("0.1.0 handed out a cookie here too"), 16).unwrap();
        let d = engine.arrive(&a, &who, id);
        let cookie = d.issue.map(|i| set_cookie(&signer.seal(i.token, ip, agent), i.life_s, v["https"] == true));
        let got = serde_json::json!({ "lane": d.lane.name(), "verdict": name(d.verdict), "act": name(d.act), "ms": d.expected_ms });
        let mut want = v["want"].clone();
        assert_eq!(cookie.as_deref(), want["cookie"].take().as_str(), "line {i}");
        want.as_object_mut().unwrap().remove("cookie");
        assert_eq!(got, want, "line {i}");
        if d.act == Verdict::Admit {
            under.insert(n, (d, path.to_owned(), query.map(str::to_owned)));
        }
        n += 1;
    }
    assert_eq!(n, 1498);
}
