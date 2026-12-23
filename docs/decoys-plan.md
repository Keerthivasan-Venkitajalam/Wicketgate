# Decoys: research and plan

Status: **planned, nothing here is built yet.** Research done on 23 December 2026.

## What the evidence says

- Simple planted decoys work. Real break-ins fell [from 26 of 40 to 5 of 40 for Claude Opus 4.8, and from 20 to 0 for ARTEX](https://arxiv.org/html/2611.07611). One run per task, in a laboratory.
- Another study is less kind: with 13 static defences together, [18 of 45 attacks still succeeded; adaptive decoys got it to 0](https://arxiv.org/html/2607.26998v1). The authors tested their own system.
- Fake secrets that raise an alarm would have stopped [1,209 of 1,294 sandbox escapes](https://www.anthropic.com/research/honeytokens), with no false alarm in 459 clean sessions. A replay, not live use.
- Obvious fakes are recognised. Told what to look for, AI attackers spotted honeypots [97 % of the time instead of 19 %](https://arxiv.org/html/2609.26555).
- AI agents answer in [about 1.7 seconds; people need several](https://arxiv.org/html/2410.13919). A hint, not proof.
- Not measured anywhere we found: how well this works against ordinary scrapers. Decoys do not stop DDoS.

## Closest tools

- [SAP cloud-active-defense](https://github.com/SAP/cloud-active-defense) plants decoys in an existing app through a proxy. Needs Envoy.
- [Krawl](https://github.com/BlessedRebuS/Krawl) serves fake pages; nginx has to route the real traffic.
- What we could add: one program, decoys that never cover a real page, and the page-cost budget already here.

## Design

1. **Never cover a real page.** Ask the site first; answer with a decoy only where it says 404. Sites that answer 200 to everything get no decoys.
2. **Find real leaks.** If the real site answers `/.env` or `/.git/config` with 200 and it is not HTML, raise an alarm.
3. **Bait passwords,** different for every visitor and derived from the key, so use from another address links the two. Watch for them on the real login too.
4. **A small game.** Bait file, fake login, fake console with a written instruction. How far someone gets, and how fast, suggests script, AI agent or person. Shown as a guess.
5. **Different on every site,** derived from the key, to avoid one fingerprint.
6. **Robots trap.** A path that only `robots.txt` mentions, as forbidden, and a hidden link on the waiting page. Whoever follows gets a smaller share and a page that explains how to crawl politely.
7. **One risk picture** on the dashboard: what attackers look for, each visitor's steps, real leaks, and what-if runs through `replay`.
8. `wicketgate audit` for the owner's own site, private addresses only.

## Limits we keep

- Off by default. Observe mode never blocks.
- Passwords people type are never stored; only whether they match our bait.
- No attacking back, no malware, no tricking agents into revealing their own secrets.
- Containment is short and tied to address and browser, because home addresses are shared.
- Proven search engines are never trapped.

## Where it goes

`src/decoy.rs` (bait, paths, game, sessions), a hook in `src/proxy.rs` after the site's answer, `decoys` in `src/config.rs`, a section in the dashboard, black-box tests, and a scanner, an agent and a person in `demo`.
