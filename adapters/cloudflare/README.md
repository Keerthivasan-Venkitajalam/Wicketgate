# Wicketgate on Cloudflare

A Cloudflare Worker that stands in front of your site. It learns what each kind of page costs, and
when the site is short of time it lets people read on while crawlers wait.

It runs the engine of the [Wicketgate proxy](../../), compiled to WebAssembly: the same cost model,
budget, waiting line, cookies and waiting page. The proxy also checks bots against published
addresses, refuses requests that look like attacks, sets out decoys, caches and has a dashboard.
This Worker has none of these.

**It has not been run on Cloudflare itself.** It is tested and [measured](../../docs/benchmarks#the-adapters)
in `workerd`, the program Cloudflare runs Workers in, on one computer.

[DEPLOY.md](DEPLOY.md) explains how to set it up.

## How it works

```
visitor ──▶ Worker ──1──▶ Durable Object: the engine and the waiting line
              │  ◀─────── go ahead, or the waiting page
              ├────2────▶ your site
              └────3────▶ Durable Object: what the page cost
```

A budget only means something if it is counted in one place, and a Worker runs in many. So one
[Durable Object](https://developers.cloudflare.com/durable-objects/) decides for the whole site. If
a request has to stand in line, its answer simply takes longer. The third step happens after the
visitor has got the page.

## What that means for you

- **Every request takes a trip to the object**, which lives in one place in the world. For a visitor
  far from it that is a noticeable delay, also when the site is quiet.
- **It has a ceiling.** Cloudflare gives one object [about 1,000 requests a second](https://developers.cloudflare.com/durable-objects/platform/limits/),
  and each visit uses two. Under a flood larger than that, requests the object does not answer go
  to your site without waiting. Several objects would each hand out the whole budget, so there is
  no setting for that.
- **Both the Worker and the object are billed**, also while requests stand in line. Give the Worker
  only the routes that need it, and leave images and styles out.
- **It forgets.** What it has learned lives in memory. When Cloudflare moves or restarts the object,
  it learns again.
- **It has to be told when a visitor leaves**, so that it can stop working for them. Cloudflare does that
  for Workers with a compatibility date of 2026-11-17 or later. `workerd` on your own computer only notices
  connections that are reset, and on Windows not even those.
- **It measures time to the first byte**, from the Worker. That includes the way to your site.
- **Your site must not be reachable around it.** Crawlers that know its address skip the gate.
- **Crawlers that say who they are count as strangers**, because their names can be faked and this
  Worker cannot check them.

## Settings

Set them in `wrangler.toml`.

| Variable | Default | |
|---|---|---|
| `ORIGIN` | | Your site, such as `https://origin.example.com`. Required |
| `MODE` | `observe` | `protect` makes requests wait |
| `CAPACITY` | `2` | Requests your site can work on at once |
| `TARGET` | `0.7` | Share of the site's time that may be used |
| `STRANGERS` | `0.4` | Most of that time strangers may use together |
| `OPEN` | | More paths that never wait, separated by commas, such as `/health,/feeds/**`. `robots.txt`, `/.well-known/` and git never do |
| `STATS_PATH` | | Shows what the gate has seen as JSON at this path, to anyone who knows it |
| `IP_HEADER` | `cf-connecting-ip` | Where the visitor's address is. Only for running it elsewhere |
| `WICKET_SECRET` | random | Signs the cookies. A secret, not a variable. Without it, visitors who have waited start again whenever the gate restarts |

## Develop

```sh
rustup target add wasm32-unknown-unknown
cargo install worker-build
npm install
npm run build
npm test
```

The tests run the Worker in `workerd` in front of a small site on the same computer. They need no
account.
