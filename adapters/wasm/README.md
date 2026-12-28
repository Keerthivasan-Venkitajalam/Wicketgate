# @wicketgate/wasm

[`wicketgate-core`](../../wicketgate-core), the engine of the Wicketgate proxy, compiled to
WebAssembly for Node, Deno, Bun and browsers. It learns what each kind of page costs, rations your
app's time in seconds, and keeps the order of the waiting line.

This package only decides. Holding a request back, sending the waiting page and measuring how long
your app took is up to you. For a Node app, [`@wicketgate/node`](../node) does all that.

It is not on npm. Build it here:

```sh
bash build.sh          # pkg/ for Node, pkg-web/ for Deno, Bun and browsers, pkg-bundler/
bash build.sh node     # only pkg/
npm test
```

That needs Rust and `wasm-bindgen`; the script says which version. The result is about 210 KB.

## Use

```js
const { WicketGate } = require("./pkg/wicketgate_wasm.js");

const gate = new WicketGate({ secret: process.env.WICKET_SECRET, capacity: 2, mode: "protect" }, performance.now());

const g = gate.arrive(
  { method: "GET", url: "/ada/compiler?tab=log", ip, userAgent, accept, cookie, https: true },
  performance.now(), // a clock that never goes back
  Date.now(),        // the time of day, for the cookies
);

switch (g.act) {
  case "go":    // handle it now, and remember g.token
  case "line":  // hold it until called() returns g.token
  case "reply": // send g.status, g.headers and g.body instead
}
```

With `go` and `line`, tell the gate how it went:

```js
gate.answered(g.token, status, performance.now()); // the app has begun to answer
gate.finish(g.token, bytes, performance.now());    // it is over, or the visitor has left
```

After every call, ask `gate.called()` for the tokens from the line whose turn has come. While
people stand in line, call `gate.tick(performance.now())` at the time `gate.nextTick()` gives, or
a request that never ends will keep its place. If `g.cookie` is set, add it as a `Set-Cookie`
header, but only to HTML pages.

`gate.stats(performance.now())` returns what the gate has seen, and `gate.setMode()` switches
between `"observe"` and `"protect"`. The types are in the generated `.d.ts`.

## Options

`secret` is required. The others are the proxy's settings, with its defaults:

| Option | Default | |
|---|---|---|
| `capacity` | `2` | Requests the app can work on at once |
| `mode` | `"observe"` | `"observe"` makes nobody wait and counts who would have |
| `target` | `0.7` | Share of the app's time that may be used |
| `strangers` | `0.4` | Most of that time strangers may use together |
| `collectors` | `"limit"` | `"block"` refuses requests in the `collector` lane |
| `collectorsShare` | `0.1` | Their share otherwise |
| `open` | `[]` | More paths that never wait, such as `/feeds/**` |
| `forgetMs` | off | Stop counting requests that were never finished |

`npm test` replays a [recording](../../wicketgate-core/vectors) of the engine in Rust and expects
the same decisions, to the last bit.
