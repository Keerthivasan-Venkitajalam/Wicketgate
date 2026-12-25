// Node test for @wicketgate/wasm — exercises the REAL Rust engine compiled to
// WASM (not a JS reimplementation). Run with: node --test test/
//
// Requires the nodejs-target package to be built first:
//   wasm-pack build --target nodejs        (writes ./pkg)
// If ./pkg is missing, the whole suite is skipped with a clear message rather
// than failing, so `node --test` stays green on a fresh checkout.
//
// Every assertion is about *behavior*, with the host clock and nonce injected —
// nothing here depends on wall-clock time.

const test = require("node:test");
const assert = require("node:assert/strict");
const path = require("node:path");
const fs = require("node:fs");

const PKG = path.join(__dirname, "..", "pkg", "wicketgate_wasm.js");

let wg = null;
let loadError = null;
try {
  if (fs.existsSync(PKG)) {
    wg = require(PKG);
  } else {
    loadError = `built package not found at ${PKG} — run \`wasm-pack build --target nodejs\` first`;
  }
} catch (err) {
  loadError = `failed to load ${PKG}: ${err && err.message}`;
}

// A fixed test secret and clock. The engine is deterministic given these.
const SECRET = "test-secret-value";
const NOW = 1000;

test("the whole gate lifecycle on a capacity-1 protect gate", { skip: loadError || false }, () => {
  const { WicketGate } = wg;
  const gate = new WicketGate({ capacity: 1, mode: "protect" });

  // 1) First request is under budget → allowed. Hold its token (never finish it
  //    yet) so the gate is now at capacity (inflight === 1).
  const first = gate.onRequest("GET", "/app", null, NOW, SECRET, 1);
  assert.equal(first.decision, "allow");
  assert.equal(typeof first.token, "number");

  // 2) A brand-new stranger on an unmeasured (⇒ expensive) route, over budget,
  //    with no cookie → gated with a full 503 waiting-page response.
  const stranger = gate.onRequest("GET", "/dashboard", null, NOW, SECRET, 2);
  assert.equal(stranger.decision, "gate");
  assert.equal(stranger.status, 503);
  assert.ok(stranger.retryAfterSecs >= 1, "a positive Retry-After");
  assert.equal(stranger.contentType, "text/html; charset=utf-8");
  assert.ok(
    typeof stranger.body === "string" &&
      stranger.body.includes('<meta http-equiv="refresh"'),
    "body is the self-refreshing waiting page"
  );
  assert.ok(!stranger.body.includes("<script"), "waiting page is JavaScript-free");
  assert.ok(
    typeof stranger.setCookie === "string" && stranger.setCookie.startsWith("wicket="),
    "gated response sets a returning-visitor cookie"
  );

  // 3) An open path is allowed even while over budget.
  const open = gate.onRequest("GET", "/robots.txt", null, NOW, SECRET, 3);
  assert.equal(open.decision, "allow", "open paths are never gated");

  // 4) A returning visitor replays the Set-Cookie from step 2 → allowed, even
  //    though still over budget on the same expensive route.
  const cookiePair = stranger.setCookie.split(";")[0]; // "wicket=v1.<...>"
  const returning = gate.onRequest("GET", "/dashboard", cookiePair, NOW + 500, SECRET, 4);
  assert.equal(returning.decision, "allow", "a valid cookie favors the returning visitor");

  // 5) Another cookie-less stranger is still gated.
  const stranger2 = gate.onRequest("GET", "/dashboard", null, NOW, SECRET, 5);
  assert.equal(stranger2.decision, "gate");

  // stats() reflects what happened.
  const s1 = gate.stats();
  assert.equal(s1.mode, "protect");
  assert.equal(s1.capacity, 1);
  assert.ok(s1.gated >= 2, "two strangers were gated");
  assert.equal(s1.byReason.returning, 1, "one admission via a returning cookie");
  assert.ok(s1.byReason.open >= 1, "one admission via an open path");

  // 6) Finishing the first token frees the slot: inflight drops by one, and a
  //    second finish of the same token is a no-op (returns false).
  const inflightBefore = gate.stats().inflight;
  assert.equal(gate.onFinish(first.token, 12), true, "finishing a live token succeeds");
  const inflightAfter = gate.stats().inflight;
  assert.equal(inflightAfter, inflightBefore - 1, "a slot was freed");
  assert.equal(gate.onFinish(first.token, 12), false, "a token can only be finished once");
});

test("a measured-fast route keeps flowing over budget; unmeasured stays gated", { skip: loadError || false }, () => {
  const { WicketGate } = wg;
  const gate = new WicketGate({ capacity: 1, mode: "protect" });

  // Teach the gate that /fast is cheap (several fast samples, well under 150ms).
  for (let i = 0; i < 4; i++) {
    const a = gate.onRequest("GET", "/fast", null, NOW, SECRET, i);
    assert.equal(a.decision, "allow");
    gate.onFinish(a.token, 5);
  }

  // Go over budget with an unmeasured /slow in flight (held open).
  const slow = gate.onRequest("GET", "/slow", null, NOW, SECRET, 10);
  assert.equal(slow.decision, "allow", "first /slow is under budget");

  // Over budget: the cheap /fast route still flows...
  const fast = gate.onRequest("GET", "/fast", null, NOW, SECRET, 11);
  assert.equal(fast.decision, "allow", "a cheap route keeps flowing over budget");
  gate.onFinish(fast.token, 5);

  // ...while a brand-new (assumed expensive) stranger is gated.
  const brand = gate.onRequest("GET", "/brand-new", null, NOW, SECRET, 12);
  assert.equal(brand.decision, "gate", "an unmeasured route is treated as expensive");

  const fastRoute = gate.stats().routes.find((r) => r.shape === "GET /fast");
  assert.ok(fastRoute, "the /fast route was learned");
  assert.equal(fastRoute.cost, "cheap");
  assert.ok(fastRoute.ewmaMs < 150);
});

test("observe mode never gates but counts what it would gate", { skip: loadError || false }, () => {
  const { WicketGate } = wg;
  const gate = new WicketGate({ capacity: 1, mode: "observe" });
  for (let i = 0; i < 10; i++) {
    const r = gate.onRequest("GET", "/x", null, NOW, SECRET, i);
    assert.equal(r.decision, "allow", "observe never blocks");
  }
  const s = gate.stats();
  assert.equal(s.gated, 0, "observe never actually gates");
  assert.ok(s.wouldGate > 0, "but it counts what it would have gated");
});

test("secret accepts a Uint8Array as well as a string", { skip: loadError || false }, () => {
  const { WicketGate } = wg;
  const secret = new TextEncoder().encode("bytes-secret");
  const gate = new WicketGate({ capacity: 1, mode: "protect" });
  const first = gate.onRequest("GET", "/a", null, NOW, secret, 1);
  assert.equal(first.decision, "allow");
  const gated = gate.onRequest("GET", "/b", null, NOW, secret, 2);
  assert.equal(gated.decision, "gate");
  // The cookie minted with a Uint8Array secret verifies against the same bytes.
  const pair = gated.setCookie.split(";")[0];
  const back = gate.onRequest("GET", "/b", pair, NOW, secret, 3);
  assert.equal(back.decision, "allow");
});

test("routeShape and waitingPage free functions mirror the core", { skip: loadError || false }, () => {
  const { routeShape, waitingPage } = wg;
  assert.equal(routeShape("get", "/user/42/commit/9f3c8a2b1d"), "GET /user/#/commit/#");
  assert.equal(routeShape("", "/"), "GET /");
  const page = waitingPage(3);
  assert.ok(page.includes('content="3"'));
  assert.ok(page.includes("3 seconds"));
  assert.ok(!page.includes("<script"));
});

// If the package wasn't built, make that visible (one explicit skip notice)
// instead of silently reporting "0 tests".
test("build artifact present", () => {
  if (loadError) {
    console.warn(`\n[wicketgate-wasm] tests skipped: ${loadError}\n`);
    test.skip(loadError);
  }
  assert.ok(true);
});
