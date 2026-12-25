import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { IncomingMessage, ServerResponse } from 'node:http';
import { guard } from '../src/http.js';
import { mockReq, MockRes } from './harness.js';

// The in-process doubles structurally match `IncomingMessage`/`ServerResponse`
// for the surface the gate touches; cast at the call boundary.
const asReq = (r: ReturnType<typeof mockReq>): IncomingMessage => r as unknown as IncomingMessage;
const asRes = (r: MockRes): ServerResponse => r as unknown as ServerResponse;

test('http guard: stranger waits, open path and returning visitor pass', () => {
  // One guarded listener, one shared in-flight count. The handler decides
  // whether a request "holds" the slot (never ends) or finishes immediately,
  // which lets us drive the whole scenario deterministically through one gate.
  const app = guard(
    (req, res) => {
      const url = req.url ?? '';
      const hasCookie = Boolean(req.headers['cookie']);
      if (url === '/robots.txt' || hasCookie) {
        res.end('ok'); // open path and returning visitor finish at once
        return;
      }
      // The first (and only) admitted no-cookie request is our slow one: leave
      // it in flight by not ending the response.
    },
    {
      mode: 'protect',
      capacity: 1,
      secret: 'test-secret',
      patienceMs: 4000,
      openPaths: ['/robots.txt'],
      cost: () => 'expensive',
    },
  );

  // 1) Occupy the single slot with a slow request (handler never ends it).
  const slowRes = new MockRes();
  app(asReq(mockReq('/dashboard')), asRes(slowRes));
  assert.equal(slowRes.ended, false, 'the slow request stays in flight');
  assert.equal(app.stats().inflight, 1, 'the first request takes the only slot');

  // 2) A brand-new stranger to an expensive route gets the waiting page.
  const stranger = new MockRes();
  app(asReq(mockReq('/dashboard')), asRes(stranger));
  assert.equal(stranger.statusCode, 503);
  assert.equal(stranger.getHeader('retry-after'), '4', 'Retry-After in seconds');
  assert.match(stranger.body, /http-equiv="refresh"/, 'no-JS self-refreshing page');
  assert.match(stranger.body, /One moment, please/);
  const setCookie = stranger.setCookie();
  assert.ok(setCookie, 'a signed cookie is set so the next try is favored');
  assert.match(setCookie!, /^wicket=/);
  assert.match(setCookie!, /HttpOnly/);
  assert.match(setCookie!, /SameSite=Lax/);

  // 3) An open path is never gated, even while over budget.
  const open = new MockRes();
  app(asReq(mockReq('/robots.txt')), asRes(open));
  assert.equal(open.ended, true, 'the open path reached the handler');
  assert.notEqual(open.statusCode, 503);

  // 4) A returning visitor replays the signed cookie and passes to the handler.
  const cookie = stranger.cookiePair()!;
  const returning = new MockRes();
  app(asReq(mockReq('/dashboard', { cookie })), asRes(returning));
  assert.equal(returning.ended, true, 'valid cookie is favored over budget');
  assert.notEqual(returning.statusCode, 503);

  // Release the pinned slot; the in-flight count returns to zero.
  slowRes.end('done');
  assert.equal(app.stats().inflight, 0);

  const s = app.stats();
  assert.equal(s.gated, 1, 'only the stranger was gated');
  assert.equal(s.byReason.open, 1);
  assert.equal(s.byReason.returning, 1);
  assert.equal(s.byReason.underBudget, 1, 'only the first slow request was under budget');
});

test('http guard: under capacity, nobody is gated; stats/reset are exposed', () => {
  const app = guard((_req, res) => res.end('ok'), {
    mode: 'protect',
    capacity: 4,
    secret: 's',
    cost: () => 'expensive',
  });
  for (let i = 0; i < 4; i++) {
    const res = new MockRes();
    app(asReq(mockReq(`/p/${i}`)), asRes(res));
    assert.notEqual(res.statusCode, 503);
  }
  assert.equal(app.stats().gated, 0);
  assert.equal(app.stats().admitted, 4);

  app.reset();
  assert.equal(app.stats().admitted, 0, 'reset clears the counters');
});
