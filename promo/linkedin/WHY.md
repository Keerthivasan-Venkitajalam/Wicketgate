# Why the film is the way it is

Written after the film was finished, from the notes kept while it was made. Where they give no reason, the one here is what can be seen in the result. How to build it again is in [the README](../README.md).

## What was asked for

A picture, a website and a film for Wicketgate in a new style, clean and calm, and nothing like the dark gradient cards of the posts before it. The paper line from the website had to be in the film. It could be as long as it needed. Nothing was to be thrown away. And it should talk about the product, not about who made it.

## The idea

"Take a number" is what the program does. When a site runs out of time, visitors get a place in a line. So the film is about a real line of paper tickets, the kind from a bakery or a town hall. Everybody has held one, and nobody needs to know what a reverse proxy is.

Everything else follows from the ticket:

| In the film | Why |
|---|---|
| White tickets with excuses on them ("chrome, apparently", "safari, supposedly") | A crawler gives an ordinary browser's name. The ticket says what the server is told, and how far to trust it |
| One blue ticket | The person. One colour in a white film, so you find it without being told where to look |
| An address on every ticket, going past faster and faster | The reason a limit per address does nothing: each address comes once and is gone |
| A gate with a small blue door | It is the logo, built as a real thing. A wicket gate is a small door in a large one |
| Stacks of paper | Cost. One sheet is five milliseconds of the server's time, so the heights are true and not drawn to impress |
| Two browsers side by side | The proof, and the only part that isn't an animation. It is a recording |
| A black screen with three sentences | The limits. The picture stops so that they are read, not hidden in small print |

## The style

- **White, one blue, Inter.** The website came first and is meant to feel like a product page. The film uses the same paper, the same letters and the same blue, so whoever follows the link knows they are in the right place.
- **Real light.** Every frame is the average of 144 pictures, lit from different places in the sky, at 24 moments while the shutter is open. It started with fewer. The shadows on the floor were blotchy and fast tickets left ghost copies, and both went away with more.
- **1080 × 1350.** Portrait, because a feed is mostly read on a phone, and it takes up more of one than a square does.
- **67 seconds.** Nobody set a length. It is as long as the sentences need, with room to look.
- **The words are on screen too.** A feed starts films without sound.
- **The first frame already says "This is the line for a small website."** It has to work as a still.

## Scene by scene

| Seconds | What you see | Why it is there |
|---|---|---|
| 0 to 10.6 | The person at the front, then the whole line behind them | Start with one person and not with a technology. The camera moves back on "everybody else" |
| 10.6 to 18.4 | Addresses | The usual answer, blocking addresses, has to fail before another one makes sense |
| 18.4 to 21.4 | The gate, alone | The name, once, with nothing next to it |
| 21.4 to 25.2 | Paper stacks | The first half of the idea: it learns what pages cost |
| 25.2 to 32.2 | Tickets take turns, blue ones walk past the line | The second half: the expensive pages wait, readers don't |
| 32.2 to 46.2 | The same site twice | Proof, played three times as fast. The film says so |
| 46.2 to 55.2 | Three sentences on black | What it doesn't do |
| 55.2 to 67.2 | Somebody comes to the front of the line, and the name | Back to the person from the start. The last line is the whole product in five words |

## What each claim rests on

| The film says | Where it comes from |
|---|---|
| Crawlers come from home connections, with a new address every time | One operator's log: 745,104 requests in a day, each address seen once or twice. The link is in the [README](../../README.md) with the others |
| Pretending to be Chrome | The same reports: ordinary browser names |
| Blocking addresses does nothing | A limit per address never triggered there. It is short for that, not a law about every site |
| 25 ms, 60 ms, 350 ms, 500 ms, 1.5 s | The simulated site's own costs, in [`loadtest/src/origin.rs`](../../loadtest/src/origin.rs). Five, 12, 70, 100 and 300 sheets |
| People who are already reading go first | [`wicketgate-core/src/gate.rs`](../../wicketgate-core/src/gate.rs) |
| 3 pages and 18 pages in 36 seconds | Counted in [`recording/take.json`](recording/take.json). It is one run, used the way it came |
| Simulated crowds, on one laptop | Yes. No busy public site has run it yet |
| The slowest pages barely improve | One in twenty still takes 10 to 12 seconds: [benchmarks](../../docs/benchmarks/README.md) |
| Crawlers that wait still get in | The same page. In the flood they got three times as many pages with the gate as without it |

The addresses on the tickets are from the ranges that are set aside for examples, so nobody's own is in the picture.

## The voice

The script was recorded twice. The first version said "So I built Wicket gate" and "on my laptop". The film is about the product, so the second one says "Wicket gate stands in front" and "on one laptop". All four readings are in [`voice/`](voice), and [`voice/scripts.md`](voice/scripts.md) has both texts word for word.

The film uses the first reading of the second script, because "keep reading" is clearer in it. It is cut into sentences and each one is put on its scene ([`voice/cues.mjs`](voice/cues.mjs)). A free computer voice stood in while the timing was worked out. The finished mix was then transcribed by a speech model, to check that every line is there and in its place.

## The sound

There are no samples in it. [`sound.mjs`](sound.mjs) works everything out from the picture: a tick for every ticket that passes, a sheet for every sheet that lands. In the recording every page that opens is a note, low without the gate and higher with it, so you hear the difference as well. A quiet chord lies under it and thins out for the limits.

## What changed on the way

- **The first cut was mostly flat.** Paper tickets at the start and the end, and flat dots in between. Now every scene of the idea is made of the same paper. The old one is in [`first-cut/`](first-cut).
- **The race was recorded again** at double sharpness, so that the website and the film show the same run. The older take ended 3 to 21 and the new one 3 to 18. The new one is used although it looks worse. The older one was overwritten, and it is the only thing that is gone.
- **A crowd table was wrong.** While the numbers were checked, a claim of 0.25 to 0.4 seconds turned out to be too good. Sixteen crowds were run, three of them were slower, and the README now says so.
- **"The same engine everywhere" was wrong too,** at that time. The docs said it about the Cloudflare and WebAssembly versions, and that was corrected before the film came out.

## What is stored, and what isn't

Here: the film with voice, without voice and silent, captions, every 3D shot on its own, the recording behind the race, the first cut, all four readings, both scripts, the posts, and the code of every scene and sound.

Not here: the single frames and `sound.wav`. They are large, and `node render.mjs film frames/film` in `site/tickets` and `node linkedin/make.mjs` in `promo` make them again.
