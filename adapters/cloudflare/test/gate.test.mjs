/** The Worker in front of a small site, both on this computer. Build it first: `npm run build`. */

import assert from 'node:assert/strict';
import { createServer, request } from 'node:http';
import { after, before, beforeEach, test } from 'node:test';
import { start } from './local.mjs';

const pause = (ms) => new Promise((f) => setTimeout(f, ms));
async function until(so) {
  for (let i = 0; !(await so()); i++) {
    if (i > 200) throw new Error(`never happened: ${so}`);
    await pause(10);
  }
}

let site, origin, running;
/** What reached the site: path, cookie, and whether the visitor left before the answer. */
let seen = [];

before(async () => {
  site = createServer((req, res) => {
    const visit = { path: req.url, method: req.method, cookie: req.headers.cookie, left: false, body: '' };
    seen.push(visit);
    res.on('close', () => (visit.left = !res.writableEnded));
    req.on('data', (d) => (visit.body += d));
    const answer = () => {
      if (req.url === '/old') return res.writeHead(302, { location: '/new' }).end();
      if (req.url === '/api') return res.writeHead(200, { 'content-type': 'application/json' }).end('{}');
      res.writeHead(200, { 'content-type': 'text/html', 'set-cookie': 'mine=1' }).end(`<p>${req.url}`);
    };
    setTimeout(answer, req.url.startsWith('/slow') ? 400 : req.url.startsWith('/held') ? 3000 : 1);
  });
  await new Promise((up) => site.listen(0, '127.0.0.1', up));
  origin = `http://127.0.0.1:${site.address().port}`;
});
beforeEach(() => (seen = []));
after(() => {
  site.closeAllConnections();
  site.close();
});

async function gate(t, vars = {}) {
  running = await start({ ORIGIN: origin, WICKET_SECRET: 'test', MODE: 'protect', CAPACITY: '1', STATS_PATH: '/stats', IP_HEADER: 'x-forwarded-for', ...vars });
  const { worker, url } = running;
  t.after(() => worker.dispose());
  const get = (path, headers = {}, method = 'GET', body) => {
    const req = request(new URL(path, url), { method, headers: { accept: 'text/html', 'user-agent': 'Firefox', 'x-forwarded-for': '198.51.100.7', ...headers } });
    const answer = new Promise((resolve, reject) => {
      req.on('error', reject);
      req.on('response', (res) => {
        let text = '';
        res.setEncoding('utf8').on('data', (d) => (text += d)).on('end', () => resolve({ status: res.statusCode, headers: res.headers, body: text }));
      });
      req.end(body);
    });
    return Object.assign(answer, { leave: () => req.socket.resetAndDestroy() });
  };
  const stats = async () => JSON.parse((await get('/stats')).body);
  return { get, stats };
}

test('a quiet site is left alone, and gets what the visitor sent', async (t) => {
  const { get, stats } = await gate(t);
  const a = await get('/a?x=1&y=%20', { cookie: 'theme=dark; wicket=abc' });
  assert.deepEqual([a.status, a.body, a.headers['set-cookie']], [200, '<p>/a?x=1&y=%20', ['mine=1']]);
  const form = await get('/form', {}, 'POST', 'a=1');
  assert.equal(form.status, 200);
  assert.deepEqual(seen.map((s) => [s.path, s.method, s.cookie, s.body]), [
    ['/a?x=1&y=%20', 'GET', 'theme=dark', ''],
    ['/form', 'POST', undefined, 'a=1'],
  ]);
  const moved = await get('/old');
  assert.deepEqual([moved.status, moved.headers.location], [302, '/new'], 'a redirect is for the visitor to follow');
  await until(async () => (await stats()).inFlight === 0);
  assert.equal((await stats()).lanes.stranger.admitted, 3);
});

test('a crowd gets the waiting page, and the ticket on it opens the door', async (t) => {
  const { get, stats } = await gate(t);
  await get('/slow/1');
  const asked = Array.from({ length: 25 }, (_, i) => get(`/slow/${i + 2}`));
  await pause(100);
  const program = await get('/slow/99', { accept: '*/*' });
  assert.deepEqual([program.status, program.body, program.headers['set-cookie']], [429, 'This site is busy. Please try again in a moment.\n', undefined]);
  const crowd = await Promise.all(asked);
  const turned = crowd.filter((a) => a.status === 503);
  assert.ok(turned.length > 10, `${turned.length} of 25`);
  assert.match(turned[0].body, /One moment, please/);
  assert.equal(turned[0].headers['retry-after'], '4');
  const [ticket] = turned[0].headers['set-cookie'];
  await pause(4100);
  const cookie = ticket.split(';')[0];
  const back = await get('/', { cookie });
  assert.equal(back.status, 200);
  assert.deepEqual(back.headers['set-cookie'].map((c) => c.split('=')[0]), ['mine', 'wicket']);
  assert.equal((await stats()).lanes.newcomer.admitted, 1);
  assert.equal((await get('/api', { cookie })).headers['set-cookie'], undefined, 'data gets no cookie');
  await until(async () => (await stats()).inFlight === 0);
});

test('the line holds back what the site cannot work on yet', async (t) => {
  const { get, stats } = await gate(t);
  // Two pages at once, one place.
  const [a, b] = [get('/slow/1'), get('/slow/2')];
  await until(async () => (await stats()).inLine === 1 && seen.length > 0);
  await pause(50);
  assert.equal(seen.length, 1, 'the site has seen one of them');
  assert.deepEqual([(await a).status, (await b).status], [200, 200]);
  assert.equal(seen.length, 2);
});

// workerd notices a connection that is reset, and on Windows not even that. Cloudflare says that
// its own servers notice whenever a visitor leaves.
test('visitors who leave are noticed, in line and at the site', { skip: process.platform === 'win32' }, async (t) => {
  const { get, stats } = await gate(t);
  const at = get('/held/1');
  at.catch(() => {});
  await until(() => seen.length === 1);
  const inLine = get('/held/2');
  inLine.catch(() => {});
  await until(async () => (await stats()).inLine === 1);
  inLine.leave();
  await until(async () => (await stats()).inLine === 0);
  at.leave();
  await until(async () => (await stats()).inFlight === 0);
  await until(() => seen[0].left);
  await pause(50);
  assert.equal(seen.length, 1, 'the one who left the line never reached the site');
});

test('a page that never ends gives up its place', async (t) => {
  const { get, stats } = await gate(t);
  const held = get('/held/1');
  await until(() => seen.length === 1);
  const start = performance.now();
  assert.equal((await get('/b')).status, 200);
  const waited = performance.now() - start;
  assert.ok(waited > 700 && waited < 1700, `${waited} ms`);
  assert.equal((await held).status, 200);
  await until(async () => (await stats()).inFlight === 0);
});

test('only observes unless told otherwise, and says when the site is down', async (t) => {
  const { get, stats } = await gate(t, { MODE: '', ORIGIN: origin });
  await get('/slow/0');
  const all = await Promise.all(Array.from({ length: 25 }, (_, i) => get(`/slow/${i}`)));
  assert.ok(all.every((a) => a.status === 200));
  assert.ok((await stats()).lanes.stranger.waited > 10);
  await running.worker.dispose();
  const down = await gate(t, { ORIGIN: 'http://127.0.0.1:9' });
  assert.equal((await down.get('/')).status, 502);
  await until(async () => (await down.stats()).inFlight === 0);
});
