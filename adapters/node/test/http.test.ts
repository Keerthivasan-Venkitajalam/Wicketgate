import assert from 'node:assert/strict';
import { test } from 'node:test';
import { guard } from '../src/http.js';
import { Held, pause, serve, until } from './harness.js';

const options = { mode: 'protect', capacity: 1, secret: 'test', silent: true } as const;
/** Signed in, so the budget lets them in and only the line can hold them. */
const known = { ...options, lane: () => 'regular' as const };

test('a quiet site is left alone: no cookie, no waiting', async (t) => {
  const app = guard((_req, res) => res.writeHead(200, { 'content-type': 'text/html' }).end('hello'), options);
  const get = await serve(t, app);
  const a = await get('/');
  assert.deepEqual([a.status, a.body, a.headers['set-cookie']], [200, 'hello', undefined]);
  await until(() => app.stats().inFlight === 0);
  assert.equal(app.stats().lanes.stranger.admitted, 1);
});

test('one more than the app can handle stands in line, and goes when there is room', async (t) => {
  const held = new Held();
  const app = guard(held.handler, known);
  const get = await serve(t, app);
  const first = get('/a');
  await held.reached(1);
  const second = get('/b');
  await until(() => app.stats().inLine === 1);
  assert.deepEqual(held.paths, ['/a'], 'the app has not seen the second one');
  held.answer(0);
  await held.reached(2);
  held.answer(1, 'b');
  assert.equal((await first).status, 200);
  assert.equal((await second).body, 'b');
  await until(() => app.stats().inFlight === 0);
});

test('whoever leaves the line is never handed to the app', async (t) => {
  const held = new Held();
  const app = guard(held.handler, known);
  const get = await serve(t, app);
  const first = get('/a');
  await held.reached(1);
  const second = get('/b');
  second.catch(() => {});
  await until(() => app.stats().inLine === 1);
  second.leave();
  await until(() => app.stats().inLine === 0);
  held.answer(0);
  await first;
  await pause(30);
  assert.deepEqual(held.paths, ['/a']);
  assert.equal(app.stats().inFlight, 0);
});

test('a visitor who leaves in the middle of a page makes room', async (t) => {
  const held = new Held();
  const app = guard(held.handler, known);
  const get = await serve(t, app);
  const first = get('/a');
  first.catch(() => {});
  await held.reached(1);
  const second = get('/b');
  await until(() => app.stats().inLine === 1);
  first.leave();
  await held.reached(2);
  held.answer(1);
  assert.equal((await second).status, 200);
});

test('a request that never ends gives up its place after a while', async (t) => {
  const held = new Held();
  const app = guard(held.handler, known);
  const get = await serve(t, app);
  get('/poll').catch(() => {});
  await held.reached(1);
  const start = performance.now();
  const second = get('/b');
  await held.reached(2);
  const waited = performance.now() - start;
  assert.ok(waited > 900 && waited < 2000, `${waited} ms`);
  held.answer(1);
  assert.equal((await second).status, 200);
});

test('a crowd gets the waiting page, and the ticket on it opens the door', async (t) => {
  const app = guard((req, res) => {
    setTimeout(() => res.writeHead(200, { 'Content-Type': 'text/html' }).end('page'), req.url!.startsWith('/slow') ? 400 : 1);
  }, options);
  const get = await serve(t, app);
  await get('/slow/1');
  const asked = Array.from({ length: 25 }, (_, i) => get(`/slow/${i + 2}`));
  const program = await get('/slow/99', { accept: '*/*' });
  assert.deepEqual([program.status, program.body, program.headers['set-cookie']], [429, 'This site is busy. Please try again in a moment.\n', undefined]);
  const crowd = await Promise.all(asked);
  const turned = crowd.filter((a) => a.status === 503);
  assert.ok(turned.length > 10, `${turned.length} of 25`);
  const [page] = turned;
  assert.equal(page!.headers['retry-after'], '4');
  assert.equal(page!.headers['cache-control'], 'no-store');
  assert.match(page!.body, /One moment, please/);
  const ticket = page!.headers['set-cookie']![0]!;
  assert.match(ticket, /^wicket=[\w-]+; Path=\/; Max-Age=900; HttpOnly; SameSite=Lax$/);

  await pause(4100);
  const cookie = `theme=dark; ${ticket.split(';')[0]}`;
  const back = await get('/', { cookie });
  assert.equal(back.status, 200);
  assert.match(back.headers['set-cookie']![0]!, /Max-Age=604800/, 'a pass for the next visit');
  assert.equal(app.stats().lanes.newcomer.admitted, 1);
  const forged = await get('/', { cookie: cookie.replace(/.$/, (c) => (c === 'A' ? 'B' : 'A')) });
  assert.equal(forged.status, 200);
  assert.equal(app.stats().lanes.newcomer.admitted, 1, 'a changed ticket is worth nothing');
});

test('only observes unless told otherwise', async (t) => {
  const held = new Held();
  const app = guard(held.handler, { capacity: 1, silent: true });
  const get = await serve(t, app);
  const all = Array.from({ length: 80 }, (_, i) => get(`/x/${i}`));
  await held.reached(80);
  assert.equal(app.stats().mode, 'observe');
  assert.ok(app.stats().lanes.stranger.waited > 0);
  all.forEach((_, i) => held.answer(i));
  for (const a of await Promise.all(all)) assert.deepEqual([a.status, a.headers['set-cookie']], [200, undefined]);
});

test('pictures and data get no cookie, and what the app sets itself stays', async (t) => {
  const app = guard((req, res) => {
    if (req.url === '/slow') setTimeout(() => res.end(), 900);
    else if (req.url === '/api') res.writeHead(200, ['Content-Type', 'application/json', 'Set-Cookie', 'mine=1']).end('{}');
    else if (req.url === '/raw') res.writeHead(200, ['Content-Type', 'text/html']).end('');
    else {
      res.setHeader('Set-Cookie', 'mine=1');
      res.setHeader('Content-Type', 'text/html');
      res.end('');
    }
  }, options);
  const get = await serve(t, app);
  // Enough to put the budget under pressure, which is when passes are handed out.
  await get('/slow');
  assert.deepEqual((await get('/api')).headers['set-cookie'], ['mine=1']);
  const page = await get('/page');
  assert.equal(page.status, 200);
  assert.equal(page.headers['set-cookie']![0], 'mine=1');
  assert.match(page.headers['set-cookie']![1]!, /^wicket=/);
  assert.match((await get('/raw')).headers['set-cookie']![0]!, /^wicket=/);
});

test('the address behind a proxy counts only if you say so', async (t) => {
  for (const trustProxy of [false, true]) {
    const held = new Held();
    const app = guard((_req, res) => {
      held.paths.push('');
      res.setHeader('Content-Type', 'text/html');
      setTimeout(() => res.end(''), 300);
    }, { ...options, trustProxy });
    const get = await serve(t, app);
    await get('/slow/1');
    const crowd = await Promise.all(Array.from({ length: 25 }, (_, i) => get(`/slow/${i}`, { 'x-forwarded-for': '198.51.100.7', 'x-forwarded-proto': 'https' })));
    const ticket = crowd.find((a) => a.status === 503)!.headers['set-cookie']![0]!;
    assert.equal(ticket.includes('Secure'), trustProxy);
    await pause(4100);
    const before = app.stats().lanes.newcomer.admitted;
    // The same cookie from another network. A ticket is only good where it was handed out.
    await get('/', { cookie: ticket.split(';')[0]!, 'x-forwarded-for': '192.0.2.9' });
    assert.equal(app.stats().lanes.newcomer.admitted - before, trustProxy ? 0 : 1);
  }
});
