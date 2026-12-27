// Makes the film.
//   node make.mjs                     all of it: wicketgate.mp4, wicketgate-no-voice.mp4 and wicketgate-silent.mp4
//   node make.mjs look <dir> [from] [to]   one picture for every second, to check
//   node make.mjs again <from> <to>  draw only these frames again, then put the film together
//   node make.mjs voice               only the voice again, after a change in voice/cues.mjs
// Needs the 3D shots first: node render.mjs film frames/film, in site/tickets.
import http from 'node:http';
import { createRequire } from 'node:module';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { execFileSync, spawnSync } from 'node:child_process';
import { dirname, extname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { END, FPS } from './beats.mjs';
import { CUES, FILE } from './voice/cues.mjs';

const here = dirname(fileURLToPath(import.meta.url)), root = join(here, '../..');
const [what = 'all', given, first = 0, last = 1e9] = process.argv.slice(2);
const ffmpeg = (...args) => execFileSync('ffmpeg', ['-y', '-loglevel', 'error', ...args], { stdio: 'inherit' });
const silent = join(here, 'wicketgate-silent.mp4'), sound = join(here, 'sound.wav');

/** Puts a reading of voice.md on the film, sentence by sentence. The sound steps back while somebody speaks. */
function speak() {
  const file = join(here, 'voice', FILE), loud = spawnSync('ffmpeg', ['-hide_banner', '-nostats', '-i', file, '-af', 'loudnorm=print_format=json', '-f', 'null', '-'], { encoding: 'utf8' }).stderr;
  const gain = -15.5 - +loud.match(/"input_i" : "([-\d.]+)"/)[1], all = (tag) => CUES.map((_, i) => `[${tag}${i}]`).join('');
  CUES.forEach((c, i) => { const next = CUES[i + 1]; if (next && c.at + c.to - c.from > next.at) throw new Error(`"${c.says}" runs into the next sentence`); });
  const parts = CUES.map((c, i) => { const from = Math.max(0, c.from - 0.05), long = c.to + 0.1 - from; return `[v${i}]atrim=${from}:${from + long},asetpts=PTS-STARTPTS,afade=t=in:d=0.025,afade=t=out:st=${(long - 0.07).toFixed(3)}:d=0.07,adelay=${Math.round(c.at * 1000)}:all=1[p${i}]`; });
  ffmpeg('-i', silent, '-i', file, '-i', sound, '-filter_complex',
    `[1:a]aresample=48000,highpass=f=70,volume=${gain.toFixed(2)}dB,aformat=channel_layouts=stereo,asplit=${CUES.length}${all('v')};${parts.join(';')};${all('p')}amix=inputs=${CUES.length}:normalize=0:duration=longest,apad=whole_dur=${END},alimiter=limit=0.8:level=0,asplit[voice][key];`
    + `[2:a][key]sidechaincompress=threshold=0.02:ratio=3:attack=80:release=600[under];[voice][under]amix=inputs=2:normalize=0:duration=first,alimiter=limit=0.84:level=0[a]`,
    '-map', '0:v', '-map', '[a]', '-t', String(END), '-c:v', 'copy', '-c:a', 'aac', '-b:a', '256k', '-metadata', 'title=Wicketgate (voice: elevenlabs.io)', '-movflags', '+faststart', join(here, 'wicketgate.mp4'));
}
/** The same sentences as captions: .vtt for the website, .srt for LinkedIn. */
function captions() {
  const clock = (s, dot) => new Date(Math.round(s * 1000)).toISOString().slice(11, 23).replace('.', dot);
  const lines = (dot) => CUES.map((c, i) => `${i + 1}\n${clock(c.at, dot)} --> ${clock(Math.min(c.at + c.to - c.from + 0.6, CUES[i + 1]?.at ?? END), dot)}\n${c.says}\n`).join('\n');
  writeFileSync(join(here, 'wicketgate.vtt'), `WEBVTT\n\n${lines('.')}`);
  writeFileSync(join(here, 'wicketgate.srt'), lines(','));
}
if (what === 'voice') { speak(); captions(); process.exit(); }
if (what === 'captions') { captions(); process.exit(); }

const { chromium } = createRequire(join(root, 'site/record/package.json'))('playwright-core');
const type = { '.html': 'text/html; charset=utf-8', '.mjs': 'text/javascript', '.woff2': 'font/woff2', '.png': 'image/png', '.jpg': 'image/jpeg', '.json': 'application/json' };
const server = http.createServer((req, res) => {
  const file = join(root, decodeURIComponent(req.url.split('?')[0]));
  try { const body = readFileSync(file); res.writeHead(200, { 'content-type': type[extname(file)] || 'text/plain' }).end(body); } catch { res.writeHead(404).end(); }
}).listen(0, '127.0.0.1');
await new Promise((ok) => server.once('listening', ok));
const browser = await chromium.launch({ channel: 'msedge' });
const total = Math.round(END * FPS), look = what === 'look', again = what === 'again', dir = look ? given : join(here, 'frames');
mkdirSync(dir, { recursive: true });
const wanted = [...Array(total).keys()].filter((f) => again ? f >= +given && f <= +first : !look || (f % FPS === FPS - 8 && f >= first * FPS && f < last * FPS));
// Four pages share the work.
await Promise.all([0, 1, 2, 3].map(async (k) => {
  const page = await browser.newPage({ viewport: { width: 1080, height: 1350 } });
  page.on('pageerror', (e) => console.log(String(e)));
  await page.goto(`http://127.0.0.1:${server.address().port}/promo/linkedin/film.html`);
  await page.waitForFunction(() => window.ready);
  for (let i = k; i < wanted.length; i += 4) {
    await page.evaluate((f) => window.seek(f), wanted[i]);
    writeFileSync(join(dir, `${String(look ? i : wanted[i]).padStart(4, '0')}.jpg`), await page.screenshot({ type: 'jpeg', quality: 98 }));
  }
}));
await browser.close();
server.close();
if (!look) {
  ffmpeg('-framerate', String(FPS), '-i', join(dir, '%04d.jpg'), '-c:v', 'libx264', '-preset', 'slow', '-crf', '16', '-pix_fmt', 'yuv420p', '-vf', 'scale=in_range=pc:out_range=tv:out_color_matrix=bt709:flags=lanczos+accurate_rnd+full_chroma_int+full_chroma_inp', '-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'bt709', '-color_range', 'tv', '-movflags', '+faststart', silent);
  execFileSync(process.execPath, [join(here, 'sound.mjs')], { stdio: 'inherit' });
  ffmpeg('-i', silent, '-i', sound, '-map', '0:v', '-map', '1:a', '-c:v', 'copy', '-c:a', 'aac', '-b:a', '256k', '-movflags', '+faststart', join(here, 'wicketgate-no-voice.mp4'));
  speak();
  captions();
}
