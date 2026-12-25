import { test } from 'node:test';
import assert from 'node:assert/strict';
import { koaWicketgate } from '../src/koa.js';
import { mockReq, MockRes } from './harness.js';

/**
 * A minimal fake Koa `ctx`: `req` and `res` are the in-process doubles the other
 * tests use, plus the `status`/`body`/`set` surface the adapter writes to. No Koa
 * install is needed — the adapter is duck-typed.
 */
interface FakeCtx {
  req: ReturnType<typeof mockReq>;
  res: MockRes;
  status: number;
  body: unknown;
  readonly headers: Record<string, string | string[]>;
  set(field: string, value: string | string[]): void;
  get(field: string): string | string[] | undefined;
}

function fakeCtx(url: string, opts?: { method?: string; cookie?: string }): FakeCtx {
  const headers: Record<string, string | string[]> = {};
  return {
    req: mockReq(url, opts),
    res: new MockRes(),
    status: 200,
    body: undefined,
    headers,
    set(field, value) {
      headers[field.toLowerCase()] = value;
    },
    get(field) {
      return headers[field.toLowerCase()];
    },
  };
}

// The fake ctx carries everything the adapter touches; cast at the boundary.
type KoaMw = ReturnType<typeof koaWicketgate>;
const call = (mw: KoaMw, ctx: FakeCtx, next: () => Promise<unknown>): Promise<void> =>
  mw(ctx as unknown as Parameters<KoaMw>[0], next);

test('koa middleware: stranger waits, open path and returning visitor pass', async () => {
  const gate = koaWicketgate({
    mode: 'protect',
    capacity: 1,
    secret: 'test-secret',
    patienceMs: 4000,
    openPaths: ['/robots.txt'],
    cost: () => 'expensive',
  });

  // 1) Occupy the single slot with a slow request: admitted, but its response is
  //    never ended, so it stays in flight. runGate runs synchronously, so the
  //    in-flight count is 1 as soon as the call returns.
  const slow = fakeCtx('/dashboard');
  let slowNextCalled = false;
  void call(gate, slow, async () => {
    slowNextCalled = true;
  });
  assert.equal(slowNextCalled, true, 'the first request is admitted downstream');
  assert.equal(gate.stats().inflight, 1, 'the first request takes the only slot');

  // 2) A brand-new stranger to an expensive route is handed the waiting page and
  //    is not passed downstream.
  const stranger = fakeCtx('/dashboard');
  let strangerNextCalled = false;
  await call(gate, stranger, async () => {
    strangerNextCalled = true;
  });
  assert.equal(strangerNextCalled, false, 'the stranger never reaches the app');
  assert.equal(stranger.status, 503);
  assert.equal(stranger.get('retry-after'), '4', 'Retry-After in seconds');
  assert.match(String(stranger.body), /http-equiv="refresh"/, 'no-JS self-refreshing page');
  assert.match(String(stranger.body), /One moment, please/);
  const setCookie = stranger.get('set-cookie');
  assert.ok(setCookie, 'a signed cookie is set so the next try is favored');
  assert.match(String(setCookie), /^wicket=/);
  assert.match(String(setCookie), /HttpOnly/);

  // 3) An open path is never gated, even while over budget.
  const open = fakeCtx('/robots.txt');
  let openNextCalled = false;
  await call(gate, open, async () => {
    openNextCalled = true;
    open.res.end(); // finish -> the slot it briefly held drains
  });
  assert.equal(openNextCalled, true, 'the open path reaches the app');
  assert.notEqual(open.status, 503);

  // 4) A returning visitor replays the signed cookie and passes.
  const cookie = String(setCookie).split(';')[0]!;
  const returning = fakeCtx('/account', { cookie });
  let returningNextCalled = false;
  await call(gate, returning, async () => {
    returningNextCalled = true;
    returning.res.end();
  });
  assert.equal(returningNextCalled, true, 'valid cookie is favored over budget');
  assert.notEqual(returning.status, 503);

  // Release the pinned slot; the in-flight count returns to zero.
  slow.res.end('done');
  assert.equal(gate.stats().inflight, 0);

  const s = gate.stats();
  assert.equal(s.gated, 1, 'only the stranger was gated');
  assert.equal(s.byReason.open, 1);
  assert.equal(s.byReason.returning, 1);
  assert.equal(s.byReason.underBudget, 1, 'only the first slow request was under budget');
});

test('koa middleware: under capacity, nobody is gated; stats/reset are exposed', async () => {
  const gate = koaWicketgate({ mode: 'protect', capacity: 4, secret: 's', cost: () => 'expensive' });
  for (let i = 0; i < 4; i++) {
    const ctx = fakeCtx(`/p/${i}`);
    await call(gate, ctx, async () => {
      ctx.res.end('ok');
    });
    assert.notEqual(ctx.status, 503);
  }
  assert.equal(gate.stats().gated, 0);
  assert.equal(gate.stats().admitted, 4);

  gate.reset();
  assert.equal(gate.stats().admitted, 0, 'reset clears the counters');
});
