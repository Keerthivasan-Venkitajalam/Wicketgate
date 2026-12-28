"use strict";
// Run `bash build.sh node` first. No clock is read here: time is passed in.
const { test } = require("node:test");
const assert = require("node:assert/strict");
const { createHash } = require("node:crypto");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { WicketGate } = require("../pkg/wicketgate_wasm.js");

const T0 = 1_800_000_000_000;
const visit = (url, more = {}) => ({ method: "GET", url, ip: "203.0.113.7", userAgent: "Firefox", accept: "text/html", ...more });

test("makes the same decisions as the Rust engine, request for request", () => {
  const lines = readFileSync(join(__dirname, "../../../wicketgate-core/vectors/door.jsonl"), "utf8").trim().split("\n").map((l) => JSON.parse(l));
  const { options, seed } = lines.shift();
  // The recording numbers its visitors from this seed.
  assert.equal(seed, "8000000080000000");
  const { random } = Math;
  Math.random = () => 0.5;
  const gate = new WicketGate(options, 0);
  Math.random = random;

  let arrivals = 0;
  for (const [i, l] of lines.entries()) {
    const where = `line ${i + 2}`;
    if (l.mode) {
      gate.setMode(l.mode);
      continue;
    }
    if (l.stats) {
      assert.deepEqual(gate.stats(l.now), l.stats);
      continue;
    }
    if (l.arrive !== undefined) {
      arrivals += 1;
      const got = gate.arrive(
        {
          method: l.method,
          url: l.arrive,
          ip: l.ip,
          userAgent: l.agent,
          accept: l.html ? "text/html,*/*;q=0.8" : null,
          cookie: l.cookie,
          https: l.https,
          lane: l.lane,
        },
        l.now,
        T0 + l.now,
      );
      const { expectedMs, body, ...rest } = got;
      const digest = body === undefined ? {} : { body: createHash("sha256").update(body).digest("hex").slice(0, 16) };
      assert.deepEqual({ ...rest, ...digest, ms: expectedMs }, l.want, where);
    } else if (l.answered !== undefined) gate.answered(l.answered, l.status, l.now, l.work);
    else if (l.finish !== undefined) gate.finish(l.finish, l.bytes, l.now);
    else gate.tick(l.now);
    assert.deepEqual([...gate.called()], l.called, where);
    assert.equal(gate.nextTick() ?? null, l.next, where);
  }
  assert.ok(arrivals > 1000, `${arrivals} arrivals`);
});

test("says what is wrong with an option", () => {
  for (const [options, message] of [
    [{}, /`secret` must be/],
    [{ secret: "" }, /`secret` must be/],
    [{ secret: "s", capacity: 0 }, /`capacity` must be a number from 0.1/],
    [{ secret: "s", capacity: "8" }, /`capacity` must be a number/],
    [{ secret: "s", strangers: 40 }, /`strangers` must be a number from 0.01 to 1/],
    [{ secret: "s", mode: "on" }, /`mode` must be "observe" or "protect"/],
    [{ secret: "s", open: "/health" }, /`open` must be a list/],
  ]) {
    assert.throws(() => new WicketGate(options, 0), message);
  }
  const gate = new WicketGate({ secret: new Uint8Array([1, 2, 3]) }, 0);
  assert.throws(() => gate.arrive(visit("/", { lane: "vip" }), 0, T0), /no lane called "vip"/);
});

test("observes unless told otherwise", () => {
  const gate = new WicketGate({ secret: "s" }, 0);
  for (let i = 0; i < 100; i++) assert.equal(gate.arrive(visit(`/x/${i}`), 0, T0).act, "go");
  const s = gate.stats(0);
  assert.equal(s.mode, "observe");
  assert.equal(s.inFlight, 100);
  assert.ok(s.lanes.stranger.waited > 0, "and counts who would have waited");
});

test("odd calls do no harm", () => {
  const gate = new WicketGate({ secret: "s", mode: "protect" }, 0);
  const { token } = gate.arrive({ method: "GET", url: "/" }, 0, T0);
  gate.answered(999, 200, 1);
  gate.finish(999, 0, 1);
  gate.answered(token, 200, 5);
  gate.answered(token, 200, 6);
  gate.finish(token, NaN, 7);
  gate.finish(token, 0, 8);
  gate.tick(-1);
  assert.equal(gate.stats(9).inFlight, 0);
});
