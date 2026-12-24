# Changelog

## 0.1.0 – unreleased

First version.

- `courier app:create <name> --host <host>`: a bare git repository, a random per-app push token, a port, a post-receive hook
- `courier serve`: receives the push over real smart-HTTP (`git http-backend` as CGI), builds static sites, serves them
- Every deployed app is automatically fronted by its own [Wicketgate](https://github.com/Keerthivasan-Venkitajalam/Wicketgate) instance — no reverse-proxy setup by the app owner
- A `Dockerfile` or a bare `package.json` are detected and reported as not-yet-buildable, rather than silently ignored
- The registry is one small TOML file, re-read on every request so a newly created app needs no restart to become reachable
- Restarting Courier brings every already-deployed app's Wicketgate back up on its own
- `courier app:list` and `courier app:remove`; removing an app while the daemon is running stops its Wicketgate too, not just the registry entry
- `git push` now shows the deploy result itself (`remote: deployed <sha>`, or the reason it wasn't) instead of succeeding silently while the build happens invisibly on the server
- Every deploy is security-audited automatically with `wicketgate-audit` (the same scan behind `wicketgate audit`), called as a library rather than a subprocess; `git push` shows `audit: clean` or a finding count, and `courier app:audit <name>` re-runs it on demand
