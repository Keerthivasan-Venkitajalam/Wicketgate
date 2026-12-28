# Pictures, film and words

Why the film looks and sounds the way it does, and what every claim in it rests on: [**`linkedin/WHY.md`**](linkedin/WHY.md).

| File | What it is |
|---|---|
| [`image/wicketgate-promo.png`](image/wicketgate-promo.png) | The picture, 2400 × 2400. `node image/make.mjs` makes it from `promo.html` |
| [`linkedin/wicketgate.mp4`](linkedin/wicketgate.mp4) | The film, 1080 × 1350, 67 seconds, with a voice |
| [`linkedin/wicketgate-silent.mp4`](linkedin/wicketgate-silent.mp4) | The same without sound, and [without the voice](linkedin/wicketgate-no-voice.mp4) |
| [`linkedin/wicketgate.srt`](linkedin/wicketgate.srt) | Captions, to upload with the film. The website uses the [`.vtt`](linkedin/wicketgate.vtt) |
| [`linkedin/preview.gif`](linkedin/preview.gif) | A few seconds of it, for the repository's front page |
| [`linkedin/voice.md`](linkedin/voice.md) | The words. All four readings are in [`linkedin/voice/`](linkedin/voice), with [both scripts](linkedin/voice/scripts.md). `cues.mjs` there says which sentence goes where |
| [`linkedin/post.md`](linkedin/post.md) | The post that goes with it, and a [shorter one](linkedin/post-short.md) |
| [`linkedin/shots/`](linkedin/shots) | Every 3D shot on its own, without words |
| [`linkedin/first-cut/`](linkedin/first-cut) | How the film started out |
| [`launch.md`](launch.md) | Longer launch texts |

## How the film is made

1. [`site/tickets/film.mjs`](../site/tickets/film.mjs) describes every 3D shot, and `node render.mjs film frames/film` in that folder renders them. Each frame is the average of 144 pictures, lit from different places in the sky, at 24 moments while the shutter is open.
2. [`linkedin/recording/`](linkedin/recording) is a recording of two browsers in front of the real program and a simulated site, made by [`site/record`](../site/record). The website shows the same one.
3. [`linkedin/sound.mjs`](linkedin/sound.mjs) makes the sound from the picture: a tick for every ticket that passes, a sheet for every sheet that lands, a note for every page that opened in the recording.
4. `node linkedin/make.mjs` puts it all together.

The readings were made with ElevenLabs ([elevenlabs.io](https://elevenlabs.io)) and follow its terms, not this
repository's license.

One sheet of paper in the film is five milliseconds, so the stacks have the right height. The addresses on the tickets are from the ranges set aside for examples.
