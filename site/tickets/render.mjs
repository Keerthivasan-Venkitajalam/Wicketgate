// Renders the tickets. `node render.mjs try` makes one picture, `node render.mjs` all of them.
import http from 'node:http';
import { readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { dirname, join, extname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { FRAMES, hero, PROMO, OPENING, ENDING } from './shots.mjs';
import { FPS, SHOTS } from './film.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const type = { '.html': 'text/html', '.js': 'text/javascript', '.woff2': 'font/woff2' };
const server = http.createServer((req, res) => {
  const p = req.url.split('?')[0];
  const file = p.startsWith('/three/') ? join(here, 'node_modules', p) : p.startsWith('/fonts/') ? join(here, '../public', p) : join(here, 'scene.html');
  res.writeHead(200, { 'content-type': type[extname(file)] || 'text/plain' }).end(readFileSync(file));
}).listen(0);
await new Promise((ok) => server.once('listening', ok));
const browser = await chromium.launch({ channel: 'msedge', args: ['--use-angle=d3d11', '--enable-gpu', '--ignore-gpu-blocklist'] });
const page = await browser.newPage();
page.on('console', (m) => console.log(m.text())).on('pageerror', (e) => console.log(String(e)));
await page.goto('http://localhost:' + server.address().port + '/');
await page.waitForFunction(() => window.ready);
console.log(await page.evaluate(() => window.gpu));
const shoot = async (shot) => Buffer.from((await page.evaluate((s) => window.render(s), shot)).split(',')[1], 'base64');
const [what, out] = process.argv.slice(2);
if (what === 'try') {
  writeFileSync(join(out, 'hero-0.png'), await shoot({ ...hero(0), samples: 160 }));
  writeFileSync(join(out, 'hero-1.png'), await shoot({ ...hero(0.6), samples: 160 }));
  writeFileSync(join(out, 'promo.png'), await shoot({ ...PROMO, samples: 160 }));
} else if (what === 'promo') {
  writeFileSync(join(out, 'promo-tickets.png'), await shoot({ ...PROMO, samples: 384 }));
} else if (what === 'film') {
  // node render.mjs film <folder> [shot,shot] [every nth frame]
  const every = +(process.argv[5] || 1), names = process.argv[4] && process.argv[4] !== 'all' ? process.argv[4].split(',') : Object.keys(SHOTS);
  for (const name of names) {
    const { seconds, still = seconds, at } = SHOTS[name], dir = join(out, name);
    mkdirSync(dir, { recursive: true });
    await page.evaluate(() => window.forget());
    for (let i = 0, n = 0; i < Math.round(Math.min(seconds, still) * FPS); i += every, n++) {
      // The shutter is open for half of every frame.
      const steps = [...Array(24).keys()].map((k) => at((i + k / 48) / FPS));
      writeFileSync(join(dir, `${String(n).padStart(4, '0')}.png`), await shoot({ steps }));
    }
    console.log(name);
  }
} else if (what === 'video') {
  // The first cut: node render.mjs video <folder> <opening seconds> <ending seconds> [frames a second]
  const fps = +(process.argv[6] || 30);
  for (const [name, shot, seconds] of [['opening', OPENING, +process.argv[4]], ['ending', ENDING, +process.argv[5]]]) {
    const n = Math.round(seconds * fps);
    for (let i = 0; i < n; i++) writeFileSync(join(out, `${name}-${String(i).padStart(4, '0')}.png`), await shoot(shot(i / (n - 1))));
  }
} else {
  const dir = join(here, '../public/media/tickets'), tmp = join(here, 'frames/hero');
  mkdirSync(dir, { recursive: true }); mkdirSync(tmp, { recursive: true });
  for (let i = 0; i < FRAMES; i++) writeFileSync(join(tmp, `${String(i).padStart(2, '0')}.png`), await shoot(hero(i / (FRAMES - 1))));
  execFileSync('ffmpeg', ['-y', '-loglevel', 'error', '-i', join(tmp, '%02d.png'), '-c:v', 'libwebp', '-quality', '82', '-start_number', '0', join(dir, '%02d.webp')]);
}
await browser.close();
server.close();
