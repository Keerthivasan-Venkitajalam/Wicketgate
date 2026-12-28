# Design

## The idea

A crawler with a hundred thousand home addresses can look like a hundred thousand visitors. It cannot make a page cheaper to produce. So Wicketgate decides by cost first and trust second.

The first four parts below are in [`wicketgate-core`](../wicketgate-core), which the proxy and the [adapters](../adapters) share. It reads no clock and opens no connection. The rest is in the proxy only.

## Cost (`cost.rs`)

Addresses form a tree of path parts. Hashes, numbers and dates become `#`. When a folder has too many children to name, they fold into `*`. Query names count, values do not.

A sample is *measured* only if few other requests were at the site at the time; otherwise the time includes queueing and is used as an upper bound. A kind of page nobody has seen borrows the cost of its siblings.

## Budget (`gate.rs`)

One bucket holds up to eight seconds of the site's time and refills at `capacity × target`. Strangers together and collectors together have smaller buckets of their own, and each visitor with a pass has one too.

Each request must leave a reserve in the bucket. The reserve grows with the square root of the page's cost and with the distance of its lane from the front:

| Lane | Who |
|---|---|
| open | git, `robots.txt`, `/.well-known/`, your `open` paths |
| regular | here for more than a minute, or signed in |
| newcomer | waited their turn, or arrived a moment ago |
| search, assistant | proven by address or signature |
| stranger | everybody else |
| collector | proven training crawlers, and bots that cannot be checked |
| impostor | claims to be a bot it is not; refused |

An earlier version put trust before cost. Crawlers that kept cookies then used up the time of people who had just arrived, and in the simulation the gate did not help at all.

**Waiting counts.** The reserve shrinks to nothing over twelve seconds of being held. Without that, one visitor in the simulation was told "two more seconds" eight times in a row while others went past. A ticket is worth at most six seconds, for one page, so collecting tickets does not pay.

## Line (`line.rs`)

At most `capacity` requests are at the site at once. The rest wait in order of lane and cost for a short time. This keeps measurements honest: with two hundred requests at the site, everything looks slow.

If a visitor leaves, the connection to the site closes, and a site that notices can stop working on it. Many do not notice; their time is still counted.

## Cookie (`pass.rs`)

A random number, a time and an HMAC-SHA-256 over both, the browser name and the /24 or /48 network. One pass therefore cannot be shared across a swarm. The server stores no sessions. The cookie is `HttpOnly` and `SameSite=Lax`, is removed before the request reaches your site, and is set only while the site is under pressure.

## Outside the proxy (`door.rs`)

The proxy has many threads and keeps its own waiting line around the shared engine (`src/slots.rs`). A Node process, a Python app and a Durable Object do one thing at a time, so for them `door.rs` puts the engine, the line, the cookies and the waiting page together: a request arrives, and the door says go, stand in line, or send this answer. The Node, WebAssembly and Cloudflare versions run it compiled to WebAssembly. The Python version is written by hand.

What keeps them alike are [recordings](../wicketgate-core/vectors): requests and the exact decisions about them, which every version has to repeat to the last bit. Two were made with version 0.1.0, before the engine moved out of the proxy.

## Bots (`bots.rs`, `signature.rs`)

A name proves nothing; an address in the operator's published list or a valid signature (RFC 9421 with the Web Bot Auth profile) does. Keys are fetched only from directories you list in `signed_agents`, never from an address a request names.

If the lists cannot be fetched, a bot counts as *cannot be checked* rather than as false.

## Cache (`cache.rs`)

Nothing is cached unless the origin itself says `Cache-Control: public, max-age=N` (or `s-maxage`). A request carrying `Authorization`, a `Cookie`, or a `Range` is never looked up in, or allowed to populate, the cache: lookup and store both require the request to be *shareable* — the one answer given could be the right answer for anyone asking the same thing — so a shared cache can never hand one visitor's answer, or a slice of the page meant for someone else, to another. Range specifically exists because a cache that only ever holds a whole representation and quietly serves it in place of the slice a client asked for is a correctness bug real CDNs have shipped and later fixed. A `Vary` naming anything but `Accept-Encoding` also withdraws a response from caching, since keying correctly on every value a site might vary by is more machinery than a small in-memory cache is worth — and a response the origin already compressed itself (`Content-Encoding` present) is never cached either, for the same underlying reason: this cache does not key by the asker's own `Accept-Encoding`, so replaying one visitor's compressed copy to a visitor who never said they could read it is exactly the class of bug Cloudflare's own cache had to fix in 2026.

An entry stays fresh for `max-age`, then stale for the same length again: a stale hit is answered at once while a direct, ungated fetch to the origin refreshes it in the background, the same way the decoy patrol checks a bait path. Past that it is gone. Only a response with a known `Content-Length` under 512 KiB is ever buffered to be cached; anything larger, or with an unknown length, streams exactly as it always did. A cookie the origin set is read for the one visitor who triggered the fetch, then left out of what is stored.

This cache's host-based key was checked against CVE-2026-2836, a 2026 host-blind cache-poisoning bug in Cloudflare's own Pingora: its default key ignored the Host header entirely, so one tenant's content could be served under another's domain. This cache always includes the request's Host in its key, so the same class of cross-visitor poisoning is not possible here.

## WAF (`waf.rs`)

A short, deliberately incomplete list of structural signatures — path traversal, a null byte, a Log4Shell payload (plain or the nested-substitution form real scanning moved to once plain signatures started getting caught), a handful of SQL injection tautologies and probes — checked against every request before anything else, including whether its path happens to be a decoy. Encoded input is decoded up to three times before matching, closing the double-encoding bypass OWASP documents and a 2025 Coraza CVE (CVE-2025-29914) used in practice; SQL signatures are matched after replacing `/*...*/` comments with a space and collapsing whitespace, closing the comment-as-separator bypass (`UNION/**/SELECT`) that WAF vendors themselves call the most common one in the wild — though not a comment used to split a single keyword in half (`SEL/*x*/ECT`), which the ModSecurity CRS team has called next to impossible to generalise against. It is not OWASP CRS, does not claim to be, and a determined attacker who reads the source can write around every rule in it. What it catches is the much larger volume of automated, unsophisticated scanning that sends the same handful of payloads at every site it finds. `waf = false` turns it off.

## Known weaknesses

- If the first traffic after a start is already a flood, nothing can be measured cleanly, so light pages are taken for heavy ones for the first ten to twenty seconds.
- Costs are per kind of page. One enormous repository makes only its own pages dear if it is popular enough to be named separately.
- A site whose slowness depends on something other than the page, such as a backup at night, looks expensive for a while.
- Wicketgate is one process. Two of them do not share a budget.
- The budget is a promise with a limit. The bucket can go into debt by its own size and no further, so part of what a page costs beyond about eleven seconds, at the default settings, can be forgiven.
- Collectors never get pages that cost more than a fifth of the eight-second budget, about 2.2 seconds on a site with two workers, however quiet the site is.
- The WAF looks for literal patterns, after decoding up to three times. A payload split across two requests, encoded more often than that, or put together by the application later is not caught.
