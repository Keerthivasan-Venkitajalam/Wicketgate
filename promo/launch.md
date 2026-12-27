# Wicketgate launch copy (built on the real benchmark numbers)

## Short post — X / Reddit body / LinkedIn

ai crawlers coming from thousands of home ip addresses, each one once, with a normal browser name, are quietly knocking small self-hosted sites over. a limit-per-address never trips, because an address shows up once or twice and is gone.

i wanted to see if you could fix that without captchas or javascript, so i built wicketgate.

it's a reverse proxy in rust that doesn't try to guess who's human. it learns what each kind of page costs your server, and when you're short on time it makes the expensive pages take turns: people already browsing go first, strangers wait a few seconds on a plain html page, cheap pages keep flowing for everyone.

then i actually tested it, which felt like the whole point of the thing. i ran the real binary in front of a simulated site and threw a simulated crawler swarm at it over real tcp:

- a small simulated site sent about 6x the crawler work it can do: a typical page went from 11.1s to 0.4s, and people opened 3x as many.
- about 40x: people gave up on 63% of pages without it, 14% with it.
- the slowest pages barely improved. one in twenty still took 10 to 12s.
- when every crawler waited its turn like a browser, people still opened 51 pages instead of 16. at the heaviest load, 42 instead of none.
- requests from 139,000 different addresses, and the gate used 19mb of memory.

one ~8mb binary. no captcha, no js, no account, no cloud. it boots in observe mode, so you watch what it *would* do before it does anything.

if a login on the heavy pages or anubis already fixes it for you, use that. this is for when it doesn't.

numbers, method and the exact commands to reproduce are in the repo.

github.com/Keerthivasan-Venkitajalam/Wicketgate


## Show HN

Title (pick one):
- Show HN: Wicketgate – a Rust reverse proxy that rations server time to crawlers
- Show HN: I load-tested my anti-crawler proxy by sieging the real binary

First comment:

author here. this started because every self-hosted forge owner describes the same thing: the crawlers that hurt come from residential ips, a different address each time, a believable browser name, so a limit-per-ip never fires. one of them fixed it by asking for a login on the expensive pages, another by putting anubis in front, and if that works for you, do that. wicketgate is for when those pages have to stay open to everyone, or the crawlers solve the puzzle. it finds the expensive pages by measuring: it folds urls into shapes (/*/*/commit/#), learns what each costs when the site is calm, and gives you a per-second budget of work. heavy pages stop first, returning visitors and cheap pages go to the front, a stranger who has to wait gets a tiny html page that continues on its own. no proof-of-work, no js requirement.

the part i cared most about: i didn't want to ship an untested defense tool. so there's a black-box load test in the repo (loadtest/) that runs the actual release binary in front of a simulated site and hammers it with a simulated crawler swarm and simulated people over real tcp, once observing and once protecting. middle of three runs on one laptop: on a simulated 2-worker site sent about 6x the crawler work it can do, a typical page went 11.1s -> 0.4s and people opened 3x as many; at about 40x, simulated people gave up on 63% of pages without it and 14% with it. the tail barely moved (p95 is still 10 to 12s), and crawlers that keep cookies and wait still get in. when all of them did that, people opened 51 pages instead of 16, and at the heaviest load 42 instead of none, though they still gave up on 36%. 139k different addresses left the gate at 19mb. numbers and reproduce commands are in docs/benchmarks.

still honest about scope: it's a simulation on one machine, not a real public site yet, so it boots in observe mode. i'd genuinely like logs, or a real run, from anyone getting hammered right now.

there's also an opt-in decoy layer, a one-shot audit (secrets shipped in your js, missing headers, exposed source maps), node/python/cloudflare adapters and a wasm build, but the gate is the core.
