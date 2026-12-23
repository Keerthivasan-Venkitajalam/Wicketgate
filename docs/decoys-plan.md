# Decoys: research and plan

Status, 24 December 2026: **built and tested**, including `wicketgate audit`, the dashboard's decoys card, and a hidden-link robots trap. Still open: advertising the trap path in `robots.txt` itself (see point 6 below).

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

1. **Built.** Never cover a real page: ask the site first, answer with a decoy only where it says 404. Sites that answer 200 to everything get no decoys. (`decoy::Checker`, `decoy::patrol`)
2. **Built.** Find real leaks: if the real site answers `/.env` or `/.git/config` with 200 and it is not HTML, raise an alarm. (`Engine::note_leak`, shown on `/metrics` and the dashboard)
3. **Built, simplified.** Bait values are different every time they are minted, derived from the per-install key, and never written down. The plan called for tying a value to the visitor who first saw it; instead any value that verifies is treated as caught, wherever and whoever presents it — simpler, and it also catches a secret handed from one scraper to another.
4. **Built, smaller than planned.** Bait file → fake login → a fake console with a second bait and a link to a decoy backup. **Not built:** a timing-based guess at script/agent/person shown on the dashboard. The research (`1.7 s` for AI agents, humans slower) is a hint, not proof, and we did not want a confident-looking number behind a signal this weak.
5. **Built for the tokens, not for the templates.** Bait values are derived from the per-install key. The decoy HTML/text itself is still the same template on every install — a known fingerprinting weakness, named here rather than hidden.
6. **Half built.** A hidden link on the waiting page, to a path derived from the key, found only by something that reads every `href` without rendering the page — real browsers never see or reach it, by sight or by keyboard (`tabindex="-1"`, `aria-hidden`). Whoever follows it gets a page explaining `robots.txt`, not the real site. **Not built:** advertising the same path in `robots.txt` itself. That needs rewriting a file we otherwise pass straight through untouched, which is a bigger, riskier change than the hidden link alone; dropped for now, not forgotten.
7. **Partly built.** The dashboard has a Decoys card (served, caught, leaks, recent hits). Dropped: "what-if runs through `replay`" — an access log has no key to mint or verify bait with, so there is nothing meaningful to replay here.
8. **Built.** `wicketgate audit`, a one-shot report against whatever site you point it at — like `curl` or a browser's own audit panel, a local tool you run by hand, not a restriction by address.

## Limits we keep

- Off by default. Observe mode never blocks.
- Passwords people type are never stored; only whether they match our bait.
- No attacking back, no malware, no tricking agents into revealing their own secrets.
- Containment is short and tied to address and browser, because home addresses are shared.
- Proven search engines are never trapped.

## Where it goes

`src/decoy.rs` (bait, paths, game, sessions), a hook in `src/proxy.rs` after the site's answer, `decoys` in `src/config.rs`, a section in the dashboard, black-box tests, and a scanner, an agent and a person in `demo`.
