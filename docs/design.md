# Design

## The idea

A crawler with a hundred thousand home addresses can look like a hundred thousand visitors. It cannot make a page cheaper to produce. So Wicketgate decides by cost first and trust second.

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

## Line (`slots.rs`)

At most `capacity` requests are at the site at once. The rest wait in order of lane and cost for a short time. This keeps measurements honest: with two hundred requests at the site, everything looks slow.

If a visitor leaves, the connection to the site closes, and a site that notices can stop working on it. Many do not notice; their time is still counted.

## Cookie (`pass.rs`)

A random number, a time and an HMAC-SHA-256 over both, the browser name and the /24 or /48 network. One pass therefore cannot be shared across a swarm. The server stores no sessions. The cookie is `HttpOnly` and `SameSite=Lax`, is removed before the request reaches your site, and is set only while the site is under pressure.

## Bots (`bots.rs`, `signature.rs`)

A name proves nothing; an address in the operator's published list or a valid signature (RFC 9421 with the Web Bot Auth profile) does. Keys are fetched only from directories you list in `signed_agents`, never from an address a request names.

If the lists cannot be fetched, a bot counts as *cannot be checked* rather than as false.

## Cache (`cache.rs`)

Nothing is cached unless the origin itself says `Cache-Control: public, max-age=N` (or `s-maxage`). A request carrying `Authorization` or a `Cookie` is never looked up in, or allowed to populate, the cache: both the lookup and the store require the request to be anonymous, so a shared cache can never hand one visitor's answer to another. A `Vary` naming anything but `Accept-Encoding` also withdraws a response from caching, since keying correctly on every value a site might vary by is more machinery than a small in-memory cache is worth.

An entry stays fresh for `max-age`, then stale for the same length again: a stale hit is answered at once while a direct, ungated fetch to the origin refreshes it in the background, the same way the decoy patrol checks a bait path. Past that it is gone. Only a response with a known `Content-Length` under 512 KiB is ever buffered to be cached; anything larger, or with an unknown length, streams exactly as it always did. A cookie the origin set is read for the one visitor who triggered the fetch, then left out of what is stored.

## WAF (`waf.rs`)

A short, deliberately incomplete list of structural signatures — path traversal, a null byte, an unobfuscated Log4Shell payload, a handful of SQL injection tautologies and probes — checked against every request before anything else, including whether its path happens to be a decoy. It is not OWASP CRS, does not claim to be, and a determined attacker who reads the source can write around every rule in it. What it catches is the much larger volume of automated, unsophisticated scanning that sends the same handful of payloads at every site it finds. `waf = false` turns it off.

## Known weaknesses

- If the first traffic after a start is already a flood, nothing can be measured cleanly, so light pages are taken for heavy ones for the first ten to twenty seconds.
- Costs are per kind of page. One enormous repository makes only its own pages dear if it is popular enough to be named separately.
- A site whose slowness depends on something other than the page, such as a backup at night, looks expensive for a while.
- Wicketgate is one process. Two of them do not share a budget.
- The WAF's SQL and JNDI signatures are literal, decoded-once matches. A payload split across two requests, double-encoded, or built from pieces an application concatenates later is not caught.
