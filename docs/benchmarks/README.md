# Benchmarks

The release binary runs as its own process in front of a simulated site. Simulated people and a
simulated crawler swarm send it real HTTP over loopback TCP, first with the gate observing (it lets
everything through) and then protecting. The harness is [`loadtest/`](../../loadtest/), and the raw
results are beside this file, named by scenario and seed.

Each scenario ran **three times with different traffic**. The tables show the middle result, with the
lowest and highest in brackets. All on an Intel Core i9-13900H with 16 GB of RAM and Windows 11, with
the three scenarios running side by side.

## How the load compares with the site

A page's cost is a timed wait while holding one of the site's workers: commit 350 ms, blame 500 ms,
archive 1.5 s. The swarm's mix averages about 560 ms, so two workers can finish about 3.6 crawler
requests a second and six workers about 10.7.

| Scenario | Workers | People | Crawler requests | Offered load |
|---|---:|---:|---:|---:|
| Overload | 2 | 10 | 20/s | about 6× |
| Flood | 2 | 10 | 150/s | about 40× |
| Bigger site | 6 | 24 | 80/s | about 7× |

One crawler in six keeps cookies and waits its turn. The rest ask once and leave after 10 seconds.
Every crawler request comes from a new address with an ordinary browser's name. Two more scenarios, further
down, make every crawler wait.

## Results

60 seconds each, after 10 seconds of calm traffic in which the gate learns what pages cost.

**Overload**

| | Without the gate | With it |
|---|---:|---:|
| Median page time | 11.1 s (10.4–11.4) | **0.4 s** (0.4–0.4) |
| 95th percentile | 13.0 s (12.7–14.6) | 10.4 s (10.3–10.5) |
| Pages people opened | 40 (38–40) | **122** (119–123) |
| Pages people gave up on | 0 % | 1 % (0–1) |
| Crawler requests that got a page, of 1,201 | 189 | 156 |
| How busy the site was | 99 % | 75 % |
| Gate memory, peak | 22 MB | 12 MB |

**Flood**

| | Without the gate | With it |
|---|---:|---:|
| Median page time | 15.0 s (14.9–15.0) | **5.4 s** (5.2–6.4) |
| 95th percentile | 15.0 s | 12.3 s (12.3–12.4) |
| Pages people opened | 11 (9–11) | **50** (39–54) |
| Pages people gave up on | 63 % (63–70) | **14 %** (12–22) |
| Crawler requests that got a page, of about 9,000 | 56 | 170 |
| How busy the site was | 99 % | 76 % |
| Gate memory, peak | 97 MB | 14 MB |

**Bigger site**

| | Without the gate | With it |
|---|---:|---:|
| Median page time | 14.2 s (13.0–14.4) | **1.1 s** (0.7–1.8) |
| 95th percentile | 14.8 s | 12.4 s (12.2–12.5) |
| Pages people opened | 72 (71–73) | **177** (155–216) |
| Pages people gave up on | 1 % (0–1) | 1 % (1–4) |
| Crawler requests that got a page, of about 4,800 | 595 | 526 |
| How busy the site was | 99 % | 77 % |
| Gate memory, peak | 62 MB | 13 MB |

**When every crawler waits**

The hardest case for the idea: no crawler gives itself away by leaving early. Same load as Overload and
Flood, but all of them keep cookies and wait like a browser.

| Overload, every crawler waits | Without the gate | With it |
|---|---:|---:|
| Median page time | 15.0 s | **2.3 s** (1.8–3.4) |
| 95th percentile | 15.0 s | 12.5 s (10.6–13.9) |
| Pages people opened | 16 (13–16) | **51** (50–52) |
| Pages people gave up on | 47 % (47–57) | **20 %** (19–20) |
| Crawler requests that got a page, of about 1,200 | 62 (55–66) | 114 (110–143) |

| Flood, every crawler waits | Without the gate | With it |
|---|---:|---:|
| Median page time | nothing loaded | **1.7 s** (0.5–2.4) |
| 95th percentile | nothing loaded | 9.8 s (4.5–11.2) |
| Pages people opened | 0 | **42** (29–44) |
| Pages people gave up on | 100 % | **36 %** (34–44) |
| Crawler requests that got a page, of about 9,000 | 55 (53–55) | 106 (76–109) |

These ran up to four at a time.

Page times count only pages that loaded. People give up after 15 seconds, and pages still loading
when a run ended are not counted.

## Memory

A protecting gate answered 139,083 requests from 139,081 different addresses in 120 seconds, and 889
more failed. Its memory went from 9.8 MB to a peak of 19.0 MB. The gate keeps statistics for at most
100,000 addresses, so this went past that limit. One run.

## Sixteen crowds

`wicketgate demo --seconds 40 --json --dashboard off --seed 1` to `--seed 16`, eight at a time: a smaller
siege than the ones above, with a different crowd each time. The files are in [`crowds/`](crowds/).

| | Without the gate | With it |
|---|---:|---:|
| A typical page | 9.9 to 10.0 s | under 0.5 s in 13 of 16, then 0.9, 1.2 and 2.5 s |
| Pages people opened | 23 to 24 | 59 to 100 |

## The adapters

The [Node](../../adapters/node), [Python](../../adapters/python) and [Cloudflare](../../adapters/cloudflare)
versions run the same engine inside other programs. Here each of them faces the first two scenarios,
in a small app ([`loadtest/gates`](../../loadtest/gates)) that fetches every page from the simulated
site. The proxy ran again beside them, so compare them with its row here and not with the tables
above.

**Overload**

| | Pages opened, without | with | Given up on, without | with | Median page, with | 95th percentile, with | Crawler pages, with | Site busy, with |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| The proxy | 40 (39–40) | **117** (111–125) | 0 % (0–2) | 2 % (0–2) | 0.6 s (0.4–0.8) | 10.4 s (10.4–12.4) | 144 (143–156) | 74 % |
| Node | 40 | **114** (103–122) | 0 % | 0 % (0–2) | 0.8 s (0.5–1.1) | 11.4 s (11.4–11.8) | 151 (151–154) | 75 % |
| Python, ASGI | 40 (39–40) | **118** (89–125) | 0 % | 2 % (0–4) | 0.3 s (0.2–1.4) | 10.1 s (10.1–11.4) | 147 (147–160) | 74 % |
| Python, WSGI | 4 (2–4) | **95** (84–103) | 83 % (83–93) | 1 % (1–4) | 1.5 s (0.7–1.5) | 11.4 s (10.9–12.0) | 153 (142–155) | 74 % |
| Cloudflare Worker | 4 (2–4) | **124** (84–141) | 87 % (87–93) | 1 % (0–7) | 0.4 s (0.4–0.9) | 10.4 s (8.4–11.4) | 144 (144–150) | 74 % |

**Flood**

| | Pages opened, without | with | Given up on, without | with | Median page, with | 95th percentile, with | Crawler pages, with | Site busy, with |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| The proxy | 8 (6–8) | **51** (44–67) | 77 % (73–83) | 11 % (6–21) | 4.1 s (2.0–7.0) | 12.2 s (11.1–12.4) | 162 (160–166) | 76 % |
| Node | 4 (2–5) | **58** (50–61) | 93 % (91–96) | 11 % (8–17) | 1.8 s (1.0–2.9) | 12.1 s (11.2–13.1) | 174 (171–179) | 75 % |
| Python, ASGI | 2 (1–2) | **52** (51–53) | 96 % (96–98) | 15 % (15–19) | 1.1 s (1.0–2.3) | 12.6 s (12.1–13.4) | 163 (154–182) | 75 % |
| Python, WSGI | 0 | **54** (52–55) | 100 % | 14 % (13–19) | 1.6 s (1.6–3.1) | 12.1 s (12.1–13.1) | 144 (139–154) | 74 % |
| Cloudflare Worker | 0 | **56** (38–58) | 100 % | 11 % (8–24) | 4.2 s (2.4–4.9) | 13.5 s (12.7–13.8) | 147 (135–148) | 71 % |

Middle of three runs, with the lowest and highest in brackets. "Without" is the same app with the gate
observing. The raw files are in [`adapters/`](adapters/).

- **They do about what the proxy does.** Between most rows the difference is no larger than between
  three runs of the same program. The exception is WSGI under Overload, where people opened fewer pages
  than with the proxy in every run.
- **The Cloudflare row was not measured on Cloudflare.** It is the Worker in `workerd` 1.20261223, the
  program Cloudflare runs Workers in, on the same laptop as everything else. The way between a visitor,
  the Worker, the object that decides and your site is missing from these times.
- **WSGI, and `workerd` on Windows, do not notice visitors who leave,** so the site goes on working for
  them. That is why these two are so much worse without the gate.
- The Python WSGI app ran on waitress with 64 threads, the ASGI app on uvicorn, Node was version 22 and
  Python 3.12.
- The computer was not idle: other programs built and tested software at the same time. The processor was
  about 20 % busy most of the time and 60 % at most. Every gate ran its three crowds side by side, one gate after
  the other.
- Earlier runs were thrown away, because the load test itself had spoiled some of them. It left so many
  closed connections behind that Windows stopped every program for up to four seconds, and the second
  half of a run could begin while the site was still busy with the first. Both are fixed in `loadtest`,
  and then everything in this section was run again. In the proxy's flood without the gate, pauses of up
  to 0.7 seconds remained.

## What the results show

- People open two and a half to five times as many pages with the gate on in the first three scenarios.
- **If every crawler waits, the gate still helps but does not solve it.** In the flood, people gave up on
  more than a third of their pages.
- **The slowest pages barely improve.** One in twenty still takes 10 to 12 seconds, because someone new
  has to wait while the site is busy.
- **Crawlers that wait still get in.** They wait like people do, so the gate treats them the same. In
  the flood they got three times as many pages with the gate on.
- The adapters do about as well as the proxy.
- This is a simulation on one laptop. It says nothing certain about a real public site.

## Reproduce

```sh
cargo build --release
cargo run -p loadtest -- --seconds 60 --warmup-s 10 --seed 7 --no-memory --swarm 20 --people 10 --workers 2 --out overload-7.json
cargo run -p loadtest -- --seconds 60 --warmup-s 10 --seed 7 --no-memory --swarm 150 --people 10 --workers 2 --out flood-7.json
cargo run -p loadtest -- --seconds 60 --warmup-s 10 --seed 7 --no-memory --swarm 80 --people 24 --workers 6 --out bigsite-7.json
cargo run -p loadtest -- --seconds 5 --warmup-s 1 --swarm 1 --people 1 --mem-seconds 120 --out memory.json
```

For an adapter, build it and add `--gate "node loadtest/gates/node.mjs"`, `cloudflare.mjs`, `"python
loadtest/gates/asgi.py"` or `wsgi.py`, as [`loadtest`](../../loadtest/) explains.

The other seeds are 11 and 23. Add `--patient-one-in 1` to make every crawler wait (`patient-*.json`).
