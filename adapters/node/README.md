# @wicketgate/node

Wicketgate inside a Node app, as middleware for Express, Connect, Fastify, Koa or plain
`node:http`. It learns what each kind of page costs, and when the app is short of time it lets
people read on while crawlers wait.

It runs the engine of the [Wicketgate proxy](../../), compiled to WebAssembly: the same cost
model, budget, waiting line, cookies and waiting page. If you can put the proxy in front of your
app, do that instead. It also checks bots against published addresses, refuses requests that look
like attacks, sets out decoys, caches and has a dashboard. This package has none of these.

## Install

It is not on npm yet. Build it from this repository, which needs Rust and `wasm-bindgen`:

```sh
cd adapters/node
npm install
npm run build
```

Then, in your app, `npm install /path/to/wicketgate/adapters/node`. It has no other dependencies.
Node 18.3 or later; tested with 22.

## Use

```js
import express from 'express';
import { wicketgate } from '@wicketgate/node';

const app = express();
const gate = wicketgate({ capacity: 2, secret: process.env.WICKET_SECRET });
app.use(gate); // before everything else
```

It starts by observing: nobody waits, and `gate.stats()` tells how many would have, and which
pages use the most time. When that looks right, set `mode: 'protect'`.

```js
// Fastify
import { fastifyWicketgate } from '@wicketgate/node/fastify';
await app.register(fastifyWicketgate, options); // app.wicketgate.stats()

// Koa
import { koaWicketgate } from '@wicketgate/node/koa';
app.use(koaWicketgate(options));

// node:http
import { guard } from '@wicketgate/node/http';
createServer(guard((req, res) => { /* ... */ }, options)).listen(3000);
```

## Options

| Option | Default | |
|---|---|---|
| `capacity` | `2` | Requests the app can work on at once. If a page keeps the CPU busy, that is 1 for each process. If it waits for a database, it is what the database can take |
| `mode` | `'observe'` | `'protect'` makes requests wait |
| `secret` | random | Signs the cookies. Set it, or visitors start again after a restart |
| `target` | `0.7` | Share of the app's time that may be used |
| `strangers` | `0.4` | Most of that time strangers may use together |
| `open` | `[]` | More paths that never wait, such as `/health` or `/feeds/**`. `robots.txt`, `/.well-known/` and git never do |
| `trustProxy` | `false` | Read the visitor's address from `X-Forwarded-For`. Only behind a proxy that sets it |
| `lane` | | A function of the request. Return `'regular'` for people you know, such as signed-in users, or `'collector'` for a crawler you recognise |
| `collectors` | `'limit'` | `'block'` refuses requests in the `collector` lane |
| `collectorsShare` | `0.1` | Their share otherwise |
| `silent` | `false` | Do not warn about a missing `secret` |

## What visitors see

Nothing, while the app is quiet, and no cookie either. When it is busy, a page may take a moment
longer because it stands in line, and newcomers to dear pages get a page that asks them to wait
some seconds and then continues by itself. It needs no JavaScript. Scripts and other programs get
a short `429`. After that a signed cookie remembers that they have waited.

## Good to know

- **It is measured.** The [benchmarks](../../docs/benchmarks#the-adapters) put this package under
  the same simulated crowds as the proxy.
- **One process, one budget.** With several processes, each one counts for itself and only sees its
  own part of the load. Divide `capacity` between them, and give them the same `secret`.
- **It starts from nothing.** Costs are learned again after every restart.
- **It cannot help an app that is blocked.** While your code keeps the CPU busy, Node runs nothing
  else, this package included.
- **Crawlers that say who they are count as strangers**, because their names can be faked and this
  package cannot check them. Use `lane` if you can.
- It adds about 15 µs of work to a request, measured on a laptop.

## Develop

`npm run engine` builds the WebAssembly, `npm test` runs the tests: real requests to real servers
with Express, Fastify, Koa and `node:http`.
