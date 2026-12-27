// Renders the tickets. `node render.mjs try` makes one picture, `node render.mjs` all of them.
import http from 'node:http';
import { readFileSync, writeFileSync, mkdirSync, rmSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { dirname, join, extname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { FRAMES, hero, PROMO, OPENING, ENDING } from './shots.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const type = { '.html': 'text/html', '.js': 'text/javascript', '.woff2': 'font/woff2' };
const server = http.createServer((req, res) => {
  const p = req.url.split('?')[0];
  const file = p.startsWith('/three/') ? join(here, 'node_modules', p) : p.startsWith('/fonts/') ? join(here, '../public', p) : join(here, 'scene.html');
  res.writeHead(200, { 'content-type': type[extname(file)] || 'text/plain' }).end(readFileSync(file));
}).listen(7501);
const browser = await chromium.launch({ channel: 'msedge', args: ['--use-angle=d3d11', '--enable-gpu', '--ignore-gpu-blocklist'] });
const page = await browser.newPage();
page.on('console', (m) => console.log(m.text())).on('pageerror', (e) => console.log(String(e)));
await page.goto('http://localhost:7501/');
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
} else if (what === 'video') {
  // node render.mjs video <folder> <opening seconds> <ending seconds> [frames a second]
  const fps = +(process.argv[6] || 30);
  for (const [name, shot, seconds] of [['opening', OPENING, +process.argv[4]], ['ending', ENDING, +process.argv[5]]]) {
    const n = Math.round(seconds * fps);
    for (let i = 0; i < n; i++) writeFileSync(join(out, `${name}-${String(i).padStart(4, '0')}.png`), await shoot(shot(i / (n - 1))));
  }
} else {
  const dir = join(here, '../public/media/tickets'), tmp = join(here, 'frames');
  mkdirSync(dir, { recursive: true }); mkdirSync(tmp, { recursive: true });
  for (let i = 0; i < FRAMES; i++) writeFileSync(join(tmp, `${String(i).padStart(2, '0')}.png`), await shoot(hero(i / (FRAMES - 1))));
  execFileSync('ffmpeg', ['-y', '-loglevel', 'error', '-i', join(tmp, '%02d.png'), '-c:v', 'libwebp', '-quality', '82', '-start_number', '0', join(dir, '%02d.webp')]);
  rmSync(tmp, { recursive: true });
}
await browser.close();
server.close();
