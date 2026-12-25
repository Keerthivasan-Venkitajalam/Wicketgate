import { test } from 'node:test';
import assert from 'node:assert/strict';
import Fastify from 'fastify';
import { fastifyWicketgate } from '../src/fastify.js';
import type { WicketMiddleware } from '../src/index.js';

/** Flush the microtask + immediate queue so `finish` listeners have run. */
const flush = (): Promise<void> => new Promise((r) => setImmediate(r));

test('fastify plugin: stranger waits, open path and returning visitor pass', async () => {
  const app = Fastify();

  // Register the plugin, then the routes; everything loads in order at ready().
  // The plugin tags itself skip-override, so its onRequest hook is global.
  app.register(fastifyWicketgate, {
    mode: 'protect',
    capacity: 1,
    secret: 'test-secret',
    patienceMs: 4000,
    openPaths: ['/robots.txt'],
    cost: () => 'expensive',
  });

  // A controllable slow route pins the single in-flight slot. The handler only
  // runs once onRequest has admitted it, so `started` resolving means inflight===1.
  let release!: () => void;
  const held = new Promise<void>((r) => {
    release = r;
  });
  let markStarted!: () => void;
  const started = new Promise<void>((r) => {
    markStarted = r;
  });

  app.get('/dashboard', async () => {
    markStarted();
    await held;
    return 'ok';
  });
  app.get('/account', async () => 'account');
  app.get('/robots.txt', async () => 'User-agent: *');

  await app.ready();

  const gate = (): WicketMiddleware =>
    (app as unknown as { wicketgate: WicketMiddleware }).wicketgate;
  assert.ok(gate(), 'the plugin decorates the instance with the gate');

  // 1) Start the slow request; wait until its handler is running (slot pinned).
  const slow = app.inject({ method: 'GET', url: '/dashboard' });
  await started;
  assert.equal(gate().stats().inflight, 1, 'the first request takes the only slot');

  // 2) A brand-new stranger to an expensive route gets the waiting page.
  const stranger = await app.inject({ method: 'GET', url: '/dashboard' });
  assert.equal(stranger.statusCode, 503);
  assert.equal(stranger.headers['retry-after'], '4', 'Retry-After in seconds');
  assert.match(stranger.body, /http-equiv="refresh"/, 'no-JS self-refreshing page');
  assert.match(stranger.body, /One moment, please/);
  const rawCookie = stranger.headers['set-cookie'];
  const setCookie = Array.isArray(rawCookie) ? rawCookie[0] : rawCookie;
  assert.ok(setCookie, 'a signed cookie is set so the next try is favored');
  assert.match(setCookie!, /^wicket=/);
  assert.match(setCookie!, /HttpOnly/);
  assert.match(setCookie!, /SameSite=Lax/);

  // 3) An open path is never gated, even while over budget.
  const open = await app.inject({ method: 'GET', url: '/robots.txt' });
  assert.equal(open.statusCode, 200, 'the open path reached its handler');

  // 4) A returning visitor replays the signed cookie and passes to the handler.
  const cookie = setCookie!.split(';')[0]!;
  const returning = await app.inject({
    method: 'GET',
    url: '/account',
    headers: { cookie },
  });
  assert.equal(returning.statusCode, 200, 'valid cookie is favored over budget');

  // A fresh stranger to another expensive route (no cookie) is still gated.
  const stranger2 = await app.inject({ method: 'GET', url: '/account' });
  assert.equal(stranger2.statusCode, 503);

  // Release the slow request; it completes and the slot drains.
  release();
  const slowRes = await slow;
  assert.equal(slowRes.statusCode, 200);
  await flush();
  assert.equal(gate().stats().inflight, 0, 'the slot drains once the slow request ends');

  const s = gate().stats();
  assert.equal(s.gated, 2, 'the two strangers were gated');
  assert.equal(s.byReason.open, 1);
  assert.equal(s.byReason.returning, 1);
  assert.equal(s.byReason.underBudget, 1, 'only the first slow request was under budget');

  await app.close();
});

test('fastify plugin: under capacity, nobody is gated', async () => {
  const app = Fastify();
  app.register(fastifyWicketgate, { mode: 'protect', capacity: 4, secret: 's', cost: () => 'expensive' });
  app.get('/p/:id', async () => 'ok');
  await app.ready();

  for (let i = 0; i < 4; i++) {
    const res = await app.inject({ method: 'GET', url: `/p/${i}` });
    assert.equal(res.statusCode, 200);
  }

  const gate = (app as unknown as { wicketgate: WicketMiddleware }).wicketgate;
  assert.equal(gate.stats().gated, 0);

  await app.close();
});
