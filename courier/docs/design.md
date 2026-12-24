# Design

## The idea

`git push` to deploy, self-hosted, without cloning everything Coolify, Dokku or CapRover already do. Courier handles exactly one thing those don't: every app it deploys is automatically fronted by [Wicketgate](https://github.com/Keerthivasan-Venkitajalam/Wicketgate) — a cost-aware gate, decoys, a cache and a WAF — with no reverse-proxy setup by the app owner. v1 serves static sites only; see the README for what is and isn't built.

## No database (`apps.rs`)

Apps, their hosts, their hashed push tokens and their ports live in one `apps.toml` file, loaded into memory and re-read on every request that needs it (`Daemon::reload`). A handful of self-hosted apps is a handful of records; a database would add an operational dependency for no benefit at this scale.

`courier app:create`, `app:list` and `app:remove` each run as their own short-lived process, separate from the long-running `courier serve` daemon, the way `dokku apps:create` or a `git` command run against an already-running server does. They read and write `apps.toml` directly. The daemon re-reads that file at the start of every request that touches the registry — token checks, host routing, the status page — rather than caching it once at startup, so a newly created app is usable immediately and a removed one stops being trusted immediately, without restarting the daemon.

That reload is also where a removed app's Wicketgate gets stopped. `app:remove` only ever touches the file and the app's own directory on disk — it has no way to reach into the already-running daemon's own memory, where that app's spawned Wicketgate `Child` handle actually lives. So the daemon's reload compares the freshly loaded registry against the apps it currently has a running Wicketgate for, and kills whichever ones are no longer in the file. The same reload path handles both directions: a name appearing fixes authorization and routing; a name disappearing fixes which processes are still running.

## Receiving a push (`cgi.rs`, `serve.rs`)

Each app gets a real bare git repository with `http.receivepack` on and a `post-receive` hook that curls Courier's own `/_hook/<name>` endpoint on `127.0.0.1`. The smart-HTTP protocol itself is handled by spawning `git http-backend` as CGI — environment variables in, request body on stdin, a CGI header block and raw body out — rather than reimplementing the pack protocol.

A push is authorized by HTTP Basic Auth: the username is the app name, the password is a random per-app token minted at `app:create` time. Only its SHA-256 hash is stored; verification uses a constant-time compare. The username itself is never checked — the app name in the URL path is what selects the app, and the token alone is the credential.

## Building (`deploy.rs`)

`detect()` reads only root-level filenames (`git ls-tree --name-only`) to decide what a push needs: a `Dockerfile` or a bare `package.json` are both reported as not-yet-buildable rather than silently ignored. v1 only lays files out as-is.

`materialize()` turns a pushed commit into files on disk with `git archive <ref> | tar -x`, run against the bare repository directly — there is no separate working-tree checkout to go stale or conflict with a later push. The two child processes are **not** wired directly stdout-to-stdin at the OS handle level: that handoff does not reliably carry every byte on every platform (confirmed empirically — a `ChildStdout` handed straight into another child's `Stdio` on Windows silently truncated nested directory entries in testing). Courier instead reads the archive's stdout and writes to tar's stdin itself, via `tokio::io::copy`, which behaves identically everywhere. The new tree is written to a `.new` sibling directory and renamed into place only after both processes succeed, so a failed or partial build never replaces a working deploy.

## Serving (`serve.rs`)

Two listeners: a public one for git pushes and the status page, and one bound to `127.0.0.1` only that serves each app's `public/` directory, routed by the incoming `Host` header. Every app's own Wicketgate instance forwards that same `Host` header to this one shared listener, so Courier does not need a separate static-file server per app.

**Trust boundary**: the origin listener is `127.0.0.1`-only, reachable only by processes on the same machine. Those are, in practice, only the Wicketgate instances Courier itself spawned — trusted, since Courier controls their configuration. This is not a multi-tenant isolation boundary; it is adequate for a single-owner self-hosted box, which is what Courier is for.

Request paths are resolved against each app's `public/` directory with a lexical join (`safe_join`): `.`/`..` components are resolved against the root purely in memory, and the check is that the *final* resolved path still starts with the root — not that no intermediate path ever leaves it. This is deliberate: a substring check against `../` in the raw path (an earlier draft used `rel != ".." && !rel.contains("/../") && !rel.starts_with("../")`) misses a bare trailing `..` with no following slash, such as `foo/..`. Checking only the fully-resolved final path closes that regardless of how the traversal is spelled.

`safe_join` does **not** protect against a symlink inside the deployed repository's own content pointing outside `public/`. That is the app owner's own repository content — the same trust boundary as the code they chose to push — not an attack an outside request path can mount.

## Known gaps, honestly

- No Dockerfile or buildpack builds. No SSH-based push (HTTP Basic Auth only). No multi-host-per-port routing beyond the shared origin listener's Host-header dispatch.
- No file locking on `apps.toml`: `app:create` and the running daemon's `reload()` can race on the same file. Acceptable at this project's stated scale (a handful of apps, created rarely), not something a database would be justified by.
- The push itself (transferring refs) and the deploy (the hook's call to `/_hook/<name>`) are still two separate steps under the hood, and the hook's own exit code is forced to `0` so a failed deploy never makes git report the *push* as rejected — refs are already accepted by the time post-receive runs, and a nonzero hook exit does not undo that. What changed is that the hook's response (`deployed <sha>`, or why not) is `tee`'d to both a log file on the server and the hook's own stdout, which git relays to the client as `remote: ...` lines — so the result is visible in `git push`'s own output, not just on the server.
