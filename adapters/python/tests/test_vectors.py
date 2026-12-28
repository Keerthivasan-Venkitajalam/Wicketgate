"""This package shares no code with the engine in Rust. It has to decide the same, to the bit."""

import hashlib
import json
from pathlib import Path

from wicketgate._cost import CostModel, Sample
from wicketgate._door import Door
from wicketgate._gate import Limits
from wicketgate._pass import Signer

VECTORS = Path(__file__).resolve().parents[3] / "wicketgate-core" / "vectors"


def lines(name):
    with open(VECTORS / name, encoding="utf-8") as f:
        for number, line in enumerate(f, 1):
            yield number, json.loads(line)


def test_costs():
    m = CostModel()
    asked = 0
    for number, v in lines("costs-0.1.0.jsonl"):
        if "estimate" in v:
            assert m.estimate(v["estimate"], v["query"]) == v["ms"], number
            asked += 1
        else:
            m.learn(v["learn"], v["query"], Sample(v["ms"], v["measured"]), v["anonymous"])
    assert asked == 300


def test_siege():
    """What version 0.1.0 of the proxy decided. It had no `Door`, so this looks inside."""
    door = Door(Limits(), Signer(bytes([7]) * 32), 0, 0.0)
    # The recording says how crowded the site was; the line is not part of it.
    door._line.enter = lambda cost: door._line.force()
    tokens = {}
    arrivals = 0
    for number, v in lines("siege-0.1.0.jsonl"):
        if "answered" in v:
            door._unqueue(door._jobs[tokens[v["answered"]]])
        elif "finish" in v:
            job = door._jobs.pop(tokens.pop(v["finish"]))
            if "status" in v:
                job.answer = v["status"], v["work_ms"], v["company"]
            door._over(job, v.get("bytes", 0))
        else:
            door.protect = v["protect"]
            door._fresh_id = lambda: int(v["id"], 16)
            g = door.arrive(
                v["now"] * 1000.0,
                v["unix"],
                v["method"],
                v["path"],
                v.get("query"),
                v["ip"],
                v["agent"],
                "text/html" if v["html"] else None,
                v.get("cookie"),
                v["https"],
                v.get("lane"),
            )
            want = v["want"]
            cookie = g.cookie or dict(g.reply.headers if g.reply else ()).get("set-cookie")
            assert (g.lane, g.expected_ms, cookie) == (want["lane"], want["ms"], want.get("cookie")), number
            assert g.verdict == want["verdict"].split()[0], number
            act, _, wait = want["act"].partition(" ")
            if act == "admit":
                assert g.act == "go", number
                tokens[arrivals] = g.token
            elif act == "wait":
                assert dict(g.reply.headers)["retry-after"] == wait, number
            else:
                assert g.reply.status == 403, number
            arrivals += 1
    assert arrivals == 1498


def test_door():
    recorded = lines("door.jsonl")
    _, first = next(recorded)
    o = first["options"]
    door = Door(
        Limits(o["capacity"], o["target"], o["strangers"], o["collectorsShare"]),
        Signer.from_secret(o["secret"].encode()),
        int(first["seed"], 16),
        0.0,
        open=o["open"],
        forget_ms=o["forgetMs"],
    )
    arrivals = 0
    for number, v in recorded:
        if "mode" in v:
            door.protect = v["mode"] == "protect"
            continue
        now = v["now"]
        if "stats" in v:
            assert door.stats(now) == v["stats"]
            continue
        if "arrive" in v:
            arrivals += 1
            path, _, query = v["arrive"].partition("?")
            g = door.arrive(
                now,
                int((1_800_000_000_000.0 + now) / 1000.0),
                v["method"],
                path,
                query or None,
                v["ip"],
                v["agent"],
                "text/html,*/*;q=0.8" if v["html"] else None,
                v.get("cookie"),
                v["https"],
                v.get("lane"),
            )
            got = {"act": g.act, "lane": g.lane, "verdict": g.verdict, "why": g.why, "ms": g.expected_ms}
            if g.token is not None:
                got["token"] = g.token
            if g.cookie is not None:
                got["cookie"] = g.cookie
            if g.reply is not None:
                got["status"] = g.reply.status
                got["headers"] = [list(h) for h in g.reply.headers]
                got["body"] = hashlib.sha256(g.reply.body.encode()).hexdigest()[:16]
            assert got == v["want"], number
        elif "answered" in v:
            door.answered(v["answered"], v["status"], v.get("work"), now)
        elif "finish" in v:
            door.finish(v["finish"], v["bytes"], now)
        else:
            door.tick(now)
        assert door.called() == v["called"], number
        assert door.next_tick() == v["next"], number
    assert arrivals > 1000
