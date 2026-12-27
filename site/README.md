# The website

<https://keerthivasan-venkitajalam.github.io/Wicketgate/>

`bash build.sh` puts it together in `dist/`. Serve that folder with anything, for example
`python -m http.server --directory dist`. A push to `main` publishes it.

| Folder | What it is |
|---|---|
| `public/` | The page itself: plain HTML, CSS and JavaScript, no framework and nothing loaded from elsewhere |
| `engine/` | The simulation on the page. It compiles the proxy's own [`gate.rs`](../src/gate.rs) and [`cost.rs`](../src/cost.rs) to WebAssembly and builds a site, people and crawlers around them. A test checks that it tells the same story as `wicketgate demo` |
| `record/` | Makes the recordings from the real program: `npm i`, then `node record.mjs race ../../target/release/wicketgate.exe` (or `dashboard`, `waiting`, `terminal`). Needs Microsoft Edge and ffmpeg |
| `tickets/` | The paper tickets, a three.js scene: `npm i`, then `node render.mjs`. The [film](../promo) is made here too, and `build.sh` copies it to the page |

The charts are drawn from the files in [`docs/benchmarks`](../docs/benchmarks), copied as they are.
