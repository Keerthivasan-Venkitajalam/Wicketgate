<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/dashboard-dark.png">
    <img src="docs/dashboard-light.png" alt="Wicketgate's dashboard: returning visitors pass through the gate while crawler requests wait outside" width="860">
  </picture>
</p>

<h1 align="center">Wicketgate</h1>

<p align="center">Keeps a small website usable while crawlers hammer it.<br>One Rust program. No CAPTCHA, no JavaScript, no account, no cloud.</p>

---

Wicketgate is a reverse proxy that learns what each kind of page costs your server. When the server runs short of time, the expensive pages take turns: visitors who are already browsing go first, strangers wait a few seconds on a plain HTML page, and cheap pages keep flowing for everybody.

It does not try to guess who is human.

## Try it in a minute

```sh
cargo install --git https://github.com/Keerthivasan-Venkitajalam/Wicketgate
wicketgate demo
```

The demo runs on your computer only: a site that can work on two pages at once, a crawler that uses a new address for every request, and eight simulated people. Watch it at <http://127.0.0.1:9180>.

| Eight different crowds, 40 seconds each | Without | With |
|---|---:|---:|
| A typical page takes | 9.9–10.0 s | 0.25–0.40 s |
| One page in twenty is slower than | 10.2–10.3 s | 4.9–8.5 s |
| Pages eight people could open | 24 | 76–100 |
| Pages preceded by the waiting page | 0 % | 20–38 % |
| Crawler requests that got a page | 7–11 % | 18–19 % |
| How busy the site is | 100 % | 76–79 % |

This is a simulation, not a measurement of a real site. The first seconds are the worst, because nothing is known about the pages yet: in a 25-second run a typical page took 1.2 s. Crawlers get *more* pages too, because the server stops wasting time on pages nobody waits for any more.

## See what it would do to your traffic

Nothing to install in front of your site. Give it an access log:

```sh
wicketgate replay /var/log/nginx/access.log --capacity 4
```

It reads nginx, Apache and Caddy logs and reports which pages cost the most, how much work would have been saved, and how many browser-like visitors would have waited. Logs with request times (`$request_time`, `%D`, Caddy's `duration`) give a real answer; without them every page is assumed to cost the same, so only the counts mean something.

## Put it in front of a site

```sh
wicketgate run --to http://127.0.0.1:3000 --listen 127.0.0.1:8080
```

<img src="docs/waiting.png" alt="The waiting page: One moment, please. This site is busy, so visitors are taking turns. The page opens by itself in about 4 seconds." width="560">

*What a stranger sees while the site is busy. It continues by itself, without JavaScript.*

Point nginx or Caddy at port 8080 instead of 3000. Wicketgate starts in **observe** mode: everything passes, and the dashboard shows who *would* have waited. When you like what you see:

```sh
wicketgate run --to http://127.0.0.1:3000 --mode protect
```

`wicketgate init` writes a [commented settings file](wicketgate.example.toml). The [whole dashboard](docs/dashboard-full.png) shows what your pages cost, which bots are who they say they are, and why each request was let in or not. There is a [systemd unit](contrib/wicketgate.service), a [Compose file for Forgejo](contrib/compose.yml) and [notes for nginx and Caddy](docs/deploy.md).

The one setting worth thinking about is `capacity`: how many requests your site can work on at the same time. The number of CPU cores it may use is a good first guess.

## Why another one

Site owners describe the same thing again and again: the crawlers that hurt come from home connections, with a different address and a believable browser name each time.

- One small Forgejo mirror got [745,104 requests and 175 GB of traffic in 24 hours](https://blog.philipp.info/2026/08/residential-proxy-crawlers-on-a-public-forgejo-mirror/). Each address appeared once or twice, so a limit per address never triggered.
- git.kernel.org gets about 6 million requests a day, of which [about 2 % are legitimate](https://people.kernel.org/monsieuricon/creepy-crawlies). Anubis, a proof-of-work check, stops 66 %; 33 % solve it and get through. Around 14 CPU cores do nothing but render commits.
- Another Forgejo owner found that crawlers now run real browsers, [keep the cookie and follow the refresh](https://arthurbrugiere.fr/blog/2026/11/forgejo-against-ai-crawlers-with-caddy/).
- [39 of 43 libraries, archives and museums](https://www.glamelab.org/products/are-ai-bots-knocking-cultural-heritage-offline/) in a survey saw traffic rise, and 27 of them blamed AI training bots.

What helped several of them was protecting the *expensive addresses*. They found those by hand. Wicketgate finds them by measuring.

| | Decides by | Visitors need | Crawler with a real browser |
|---|---|---|---|
| Limit per address | Requests per address | – | Passes: one request per address |
| Proof of work ([Anubis](https://github.com/TecharoHQ/anubis)) | Solving a puzzle | JavaScript, by default | Passes, at some cost in CPU time |
| Tar pit ([iocaine](https://iocaine.madhouse-project.org/)) | Rules you write | – | Depends on your rules |
| **Wicketgate** | What the page costs, and whether there is time | Cookies, only while busy | Gets the time that is left over |

These combine well. A proof of work in front of Wicketgate lowers the number of requests; Wicketgate makes sure that those that pass cannot take the site down.

## How it works

1. **Learning cost.** `/ada/kernel/commit/9f3c…` and `/bob/notes/commit/77ab…` are the same kind of page. Wicketgate folds addresses into shapes such as `/*/*/commit/#` and measures how long each takes *when the site is not crowded*.
2. **A budget of time.** Two workers at 70 % give 1.4 seconds of work per second. Each request is charged what its shape costs. The dearer the page, the fuller the budget has to be, so heavy pages stop first.
3. **A short line.** Only `capacity` requests reach the site at once. Light pages and returning visitors go to the front. When a visitor leaves, their request is cancelled.
4. **Waiting instead of testing.** A stranger who has to wait gets a small HTML page that continues by itself. A signed cookie remembers how long they have waited, and the longer they wait the easier they get in, so nobody is overtaken forever.
5. **Bots that say who they are** are checked against the address lists that Google, Microsoft, Apple, OpenAI, Anthropic, Perplexity, DuckDuckGo, Mistral and Common Crawl publish, and by [Web Bot Auth](https://datatracker.ietf.org/wg/webbotauth/about/) signatures. A false Googlebot is refused. Search engines and assistants go before strangers; crawlers that collect training data share a small part of the budget, or none (`collectors = "block"`).

`robots.txt`, `/.well-known/`, git clone, fetch and push, and Git LFS never wait. More in [docs/design.md](docs/design.md).

## What it does not do

- **It does not stop crawlers from reading your site.** It limits how much of your server they can use. If you want them gone, use a login.
- **It does not save bandwidth by itself.** Large files that are cheap to produce pass.
- **A crawler that waits like a person is served like one,** within the time that is left.
- **Someone new can wait while the site is under load,** usually about four seconds and sometimes longer. Visitors without cookies wait more often.
- **Command-line tools that are not git** get `503` with `Retry-After` when there is no time. Add their paths to `open`.
- It is not protection against denial-of-service attacks that fill your network.
- It is new. I have tested it with simulated crowds and generated logs, not yet on a busy public site. Start in observe mode.

## Speed and size

On a Windows laptop, with an 8 KB page and 64 connections, it passes about 26,000 requests per second and adds about 1.7 ms to a typical one. With a single connection the added time is a fraction of a millisecond. It used 14 MB of memory in that test. The program is one file of about 8 MB with the dashboard inside.

## Privacy

Addresses are kept in memory only, shortened before they are shown, and never written to disk. While the site is quiet no cookie is set. The cookie holds a random number, a time and a signature. Nothing is sent anywhere: the only outgoing requests, apart from those to your site, fetch the public bot lists and signing keys once a day (`fetch_lists = false` turns off the lists, an empty `signed_agents` the keys).

## Contributing

[CONTRIBUTING.md](CONTRIBUTING.md) explains how to build and test. Logs from real sites under load are the most useful thing you can bring: the output of `wicketgate replay` is enough and contains no addresses. Report security problems [privately](SECURITY.md).

MIT licence. [Third-party notices](THIRD_PARTY_NOTICES.md).
