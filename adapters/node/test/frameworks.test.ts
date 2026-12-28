/** The same story in every framework: a page, the line, the waiting page. */

import assert from 'node:assert/strict';
import type { RequestListener, ServerResponse } from 'node:http';
import { test } from 'node:test';
import express from 'express';
import Fastify from 'fastify';
import Koa from 'koa';
import { wicketgate as forExpress } from '../src/express.js';
import { fastifyWicketgate } from '../src/fastify.js';
import type { WicketMiddleware, WicketOptions } from '../src/index.js';
import { koaWicketgate } from '../src/koa.js';
import { pause, serve, until } from './harness.js';

type Gate = Pick<WicketMiddleware, 'stats'>;
interface App {
  listener: RequestListener;
  gate: Gate;
}

const work = (path: string): Promise<void> => pause(path.startsWith('/slow') ? 300 : 1);

const apps: Record<string, (options: WicketOptions) => Promise<App>> = {
  async express(options) {
    const app = express();
    const gate = forExpress(options);
    app.use(gate);
    app.get('/*path', async (req, res) => {
      await work(req.path);
      res.send(`<p>${req.path}`);
    });
    return { listener: app, gate };
  },
  async fastify(options) {
    const app = Fastify();
    await app.register(fastifyWicketgate, options);
    app.get('/*', async (req, reply) => {
      await work(req.url);
      return reply.type('text/html').send(`<p>${req.url}`);
    });
    await app.ready();
    return { listener: (req, res) => app.routing(req, res), gate: (app as unknown as { wicketgate: Gate }).wicketgate };
  },
  async koa(options) {
    const app = new Koa();
    const gate = koaWicketgate(options);
    app.use(gate);
    app.use(async (ctx) => {
      await work(ctx.path);
      ctx.body = `<p>${ctx.path}`;
    });
    return { listener: app.callback(), gate };
  },
};

for (const [name, make] of Object.entries(apps)) {
  test(`${name}: a page, the line and the waiting page`, async (t) => {
    const { listener, gate } = await make({ mode: 'protect', capacity: 1, secret: 'test', silent: true, lane: (req) => (req.headers.authorization ? 'regular' : null) });
    const get = await serve(t, listener);
    const quiet = await get('/a');
    assert.deepEqual([quiet.status, quiet.body, quiet.headers['set-cookie']], [200, '<p>/a', undefined]);

    await get('/slow/1');
    const crowd = await Promise.all(Array.from({ length: 25 }, (_, i) => get(`/slow/${i}`)));
    const turned = crowd.filter((a) => a.status === 503);
    assert.ok(turned.length > 10, `${turned.length} of 25 got the waiting page`);
    assert.match(turned[0]!.body, /One moment, please/);
    assert.ok(crowd.filter((a) => a.status === 200).every((a) => a.body.startsWith('<p>/slow')));
    await until(() => gate.stats().inFlight === 0);

    // Three known visitors at once: one works, two stand in line, all get their page.
    const signedIn = { authorization: 'Basic x' };
    const three = [1, 2, 3].map((i) => get(`/slow/${i}`, signedIn));
    await until(() => gate.stats().inLine > 0);
    // One of them leaves the line, and nothing breaks.
    const fourth = get('/slow/4', signedIn);
    fourth.catch(() => {});
    await pause(20);
    fourth.leave();
    for (const a of await Promise.all(three)) assert.equal(a.status, 200);
    await until(() => gate.stats().inFlight === 0);

    const head = await get('/slow/1', {}, 'HEAD');
    assert.equal(head.body, '');
  });
}

test('koa and fastify do not write twice when the gate has answered', async (t) => {
  for (const name of ['koa', 'fastify']) {
    const { listener } = await apps[name]!({ mode: 'protect', capacity: 1, secret: 'test', silent: true, collectors: 'block', lane: () => 'collector' });
    let ends = 0;
    const get = await serve(t, (req, res: ServerResponse) => {
      const end = res.end.bind(res) as (...args: unknown[]) => ServerResponse;
      res.end = ((...args: unknown[]) => ((ends += 1), end(...args))) as typeof res.end;
      listener(req, res);
    });
    const a = await get('/');
    assert.deepEqual([a.status, a.body], [403, 'Not allowed: known to the site.\nCrawlers may read /robots.txt.\n']);
    await pause(20);
    assert.equal(ends, 1, name);
  }
});
