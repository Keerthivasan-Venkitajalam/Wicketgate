# Putting it on Cloudflare

You need a Cloudflare account with your domain on it, Node.js, and Rust with
`rustup target add wasm32-unknown-unknown`. Nobody has followed these steps to the end yet: the Worker
is tested on one computer only. Please open an issue if something is off.

1. **Give your site a second name**, such as `origin.example.com`, and make sure it answers there. The
   Worker fetches pages from it. Let only Cloudflare reach it, or crawlers can walk around the gate.

2. **Fill in [`wrangler.toml`](wrangler.toml)**: `ORIGIN` is that second name and `CAPACITY` how many
   requests your site can work on at once. Leave `MODE` at `observe`. Choose a `STATS_PATH` that is
   hard to guess, and add the routes the Worker should stand in front of:

   ```toml
   routes = [{ pattern = "example.com/*", zone_name = "example.com" }]
   ```

   A narrower pattern costs less. If your dear pages are all under `/git/`, use `example.com/git/*`.

3. **Check that it builds.** This uploads nothing:

   ```sh
   cd adapters/cloudflare
   npx wrangler deploy --dry-run --outdir dist
   ```

4. **Deploy it.**

   ```sh
   npx wrangler login
   npx wrangler deploy
   openssl rand -hex 32 | npx wrangler secret put WICKET_SECRET
   ```

5. **Watch for a day or two.** Open your `STATS_PATH`: `waited` counts the requests that would have had
   to wait, for each kind of visitor. When that looks right, set `MODE = "protect"` and deploy again.

`npx wrangler tail` shows what goes wrong, such as an origin that does not answer. To take the gate
away, remove the routes in Cloudflare's dashboard.
