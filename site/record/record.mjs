// Records the GIFs on the website. The pages forbid outside scripts, so the camera has to be let past that rule. Everything in them comes from the real program:
//   node record.mjs race|dashboard|waiting|terminal [path to wicketgate]
import { spawn, execFileSync } from 'node:child_process';
import { mkdirSync, rmSync, writeFileSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { ROUTE, origin, swarm } from './forge.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const [what, binary = join(here, '../../target/release/wicketgate')] = process.argv.slice(2);
const out = join(here, '../public/media');
const tmp = join(tmpdir(), `wicketgate-${what}-${process.pid}`);
mkdirSync(tmp, { recursive: true });
mkdirSync(out, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const running = [];

async function gate(mode, to, listen) {
  const config = join(tmp, `${mode}.toml`);
  writeFileSync(config, 'fetch_lists = false\ncache_mb = 0.0\ndecoys = false\n');
  running.push(spawn(binary, ['run', '--config', config, '--to', `http://127.0.0.1:${to}`, '--listen', `127.0.0.1:${listen}`, '--mode', mode, '--capacity', '2', '--dashboard', `127.0.0.1:${listen + 1000}`], { stdio: 'ignore' }));
  for (let n = 0; n < 100; n++) {
    if (await fetch(`http://127.0.0.1:${listen + 1000}/api/state`).then((r) => r.ok, () => false)) return;
    await sleep(100);
  }
  throw new Error(`the gate on port ${listen} did not start`);
}

/** Takes pictures until told to stop, each with the moment it was taken. */
function film(page) {
  const shots = [];
  let on = true;
  const done = (async () => {
    // Asks the browser itself: Playwright's own screenshots wait for a page that is still loading.
    const cdp = await page.context().newCDPSession(page);
    while (on) {
      const at = performance.now();
      const shot = await Promise.race([cdp.send('Page.captureScreenshot', { format: 'jpeg', quality: 94 }), sleep(1500)]).catch((e) => console.log(e.message));
      if (shot) shots.push({ at, src: `data:image/jpeg;base64,${shot.data}` });
      await sleep(Math.max(0, 55 - (performance.now() - at)));
    }
  })();
  return { shots, stop: () => { on = false; return done; } };
}
const during = (shots, at) => { let s = shots[0]; for (const x of shots) { if (x.at > at) break; s = x; } return s; };

/** Draws `count` frames with `draw`, then makes a GIF with one palette for the whole film. */
async function gif(browser, name, { width, height, count, fps, html, draw, colors = 128, scale = 1, hold = 0 }) {
  const page = await (await browser.newContext({ viewport: { width, height }, deviceScaleFactor: scale })).newPage();
  await page.setContent(html);
  await page.evaluate(() => document.fonts.ready);
  for (let i = 0; i < count; i++) {
    await draw(page, i);
    await page.evaluate(() => Promise.all([...document.images].map((i) => i.decode().catch(() => {}))));
    writeFileSync(join(tmp, `${String(i).padStart(4, '0')}.png`), await page.screenshot());
  }
  const last = String(count - 1).padStart(4, '0');
  writeFileSync(join(out, `${name}.png`), readFileSync(join(tmp, `${last}.png`)));
  const pad = hold ? `tpad=stop_mode=clone:stop_duration=${hold},` : '';
  execFileSync('ffmpeg', ['-y', '-loglevel', 'error', '-framerate', String(fps), '-i', join(tmp, '%04d.png'), '-filter_complex',
    `[0:v]${pad}split[a][b];[a]palettegen=max_colors=${colors}:stats_mode=full[p];[b][p]paletteuse=dither=none:diff_mode=rectangle`, '-loop', '0', join(out, `${name}.gif`)]);
  console.log(name, (readFileSync(join(out, `${name}.gif`)).length / 1e6).toFixed(2), 'MB', count, 'frames');
}
const INTER = `<style>@font-face{font-family:Inter;font-weight:100 900;src:url(data:font/woff2;base64,${readFileSync(join(here, '../public/fonts/inter.woff2')).toString('base64')})}</style>`;
const FONT = `font-family:Inter,"Segoe UI Variable Display","Segoe UI",sans-serif`;
const WINDOW = `.w{position:absolute;border-radius:14px;background:#fff;box-shadow:0 0 0 1px #0000000f,0 18px 44px #0000001f;overflow:hidden}
.bar{height:40px;background:#f4f4f6;display:flex;align-items:center;gap:8px;padding:0 14px;position:relative;border-bottom:1px solid #e4e4e8}.bar u{width:11px;height:11px;border-radius:50%;background:#d5d5da;display:block}
.bar span{margin:0 auto;padding:4px 14px;border-radius:7px;background:#e9e9ed;color:#515158;font-size:13px;max-width:70%;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.load{position:absolute;left:0;bottom:-1px;height:3px;background:#0071e3}`;

const run = {
  /** Two people with the same bookmarks, one site each, the same crawlers at both. */
  async race(browser) {
    await Promise.all([origin(7301), origin(7302)]);
    await Promise.all([gate('observe', 7301, 7311), gate('protect', 7302, 7312)]);
    // Both gates watch a quiet site first, then the crawlers come.
    for (const p of [7311, 7312]) for (const path of ROUTE.slice(0, 6)) await fetch(`http://127.0.0.1:${p}${path}`).then((r) => r.text());
    const stop = swarm([7311, 7312]);
    await sleep(14_000);
    const size = { width: 560, height: 520 }, seconds = 36, from = performance.now();
    const sides = await Promise.all([7311, 7312].map(async (port) => {
      const page = await (await browser.newContext({ viewport: size, deviceScaleFactor: 2, bypassCSP: true })).newPage();
      const camera = film(page), log = [];
      const reads = (async () => {
        for (const path of ROUTE) {
          const visit = { path, asked: performance.now() };
          log.push(visit);
          await page.goto(`http://127.0.0.1:${port}${path}`, { timeout: 60_000 }).catch(() => {});
          // The waiting page opens the real one by itself.
          while (performance.now() - from < seconds * 1000 && /One moment/.test(await page.title().catch(() => 'One moment'))) { visit.waited = true; await sleep(40); }
          visit.opened = performance.now();
          if (visit.opened - from > seconds * 1000) break;
          await sleep(1300);
        }
      })();
      await Promise.race([reads, sleep(seconds * 1000)]);
      await camera.stop();
      return { shots: camera.shots, log };
    }));
    stop();
    console.log(sides.map((s) => s.log.filter((v) => v.opened < from + seconds * 1000).map((v) => `${v.path.split('/').pop() || '/'} ${((v.opened - v.asked) / 1000).toFixed(1)}${v.waited ? ' waited' : ''}`).join(', ')).join('\n'));
    // The same recording is used again in the video, so the numbers agree everywhere.
    const take = join(here, 'take');
    rmSync(take, { recursive: true, force: true });
    mkdirSync(take);
    writeFileSync(join(take, 'take.json'), JSON.stringify({ seconds, sides: sides.map(({ shots, log }, i) => ({
      log: log.map((v) => ({ ...v, asked: v.asked - from, opened: v.opened - from })),
      shots: shots.map((s, n) => { const file = `${i}-${String(n).padStart(4, '0')}.jpg`; writeFileSync(join(take, file), Buffer.from(s.src.split(',')[1], 'base64')); return { at: s.at - from, file }; }),
    })) }));
    const speed = 3, fps = 10, count = Math.round((seconds / speed) * fps);
    await gif(browser, 'race', {
      width: 1240, height: 740, count, fps, hold: 2.5,
      html: `${INTER}<style>*{box-sizing:border-box}body{margin:0;background:#f5f5f7;${FONT};color:#1d1d1f}${WINDOW}
        .w{top:128px;width:560px}.w img{display:block;width:560px;height:520px}h2{position:absolute;top:26px;margin:0;font-size:21px;font-weight:600;letter-spacing:-.01em;color:#6e6e73}
        .n{position:absolute;top:50px;font-size:46px;font-weight:600;letter-spacing:-.03em;font-variant-numeric:tabular-nums}.blue{color:#0071e3}.t{position:absolute;bottom:18px;width:100%;text-align:center;font-size:17px;color:#6e6e73;font-variant-numeric:tabular-nums}</style>
        ${['Without', 'With Wicketgate'].map((t, i) => `<h2 style="left:${44 + i * 592}px" ${i ? 'class="blue"' : ''}>${t}</h2><div class="n" id="n${i}" style="left:${44 + i * 592}px"></div><div class="w" style="left:${44 + i * 592}px"><div class="bar"><u></u><u></u><u></u><span id="u${i}"></span><div class="load" id="l${i}"></div></div><img id="i${i}"></div>`).join('')}<div class="t" id="t"></div>`,
      draw: (page, f) => {
        const at = from + (f / fps) * speed * 1000;
        const view = sides.map(({ shots, log }) => {
          const n = log.filter((v) => v.opened && v.opened <= at).length, visit = [...log].reverse().find((v) => v.asked <= at);
          return { n, src: during(shots, at).src, url: `forge.example${visit?.path ?? ''}`, load: visit && !(visit.opened <= at) ? Math.min(0.92, 1 - Math.exp(-(at - visit.asked) / 4000)) : 0 };
        });
        return page.evaluate(({ view, t }) => {
          view.forEach((v, i) => {
            const by = (k) => document.getElementById(k + i);
            by('n').textContent = `${v.n} ${v.n === 1 ? 'page' : 'pages'} read`;
            by('u').textContent = v.url;
            by('i').src = v.src;
            by('l').style.width = `${v.load * 100}%`;
          });
          document.getElementById('t').textContent = `${t} seconds in, shown three times as fast`;
        }, { view, t: Math.min(seconds, Math.round((f / fps) * speed)) });
      },
    });
  },

  /** The dashboard while `wicketgate demo` turns the gate on. */
  async dashboard(browser) {
    running.push(spawn(binary, ['demo', '--seconds', '24', '--dashboard', '127.0.0.1:7380'], { stdio: 'ignore' }));
    const page = await (await browser.newContext({ viewport: { width: 1200, height: 700 }, deviceScaleFactor: 1.2, colorScheme: 'light', bypassCSP: true })).newPage();
    await sleep(800);
    await page.goto('http://127.0.0.1:7380/');
    // 24 s without the gate and 11 s of rest come first.
    await page.waitForFunction(() => document.getElementById('mode').textContent === 'Protecting', null, { timeout: 60_000 });
    await sleep(6500);
    const camera = film(page), from = performance.now(), seconds = 9, fps = 12;
    await sleep(seconds * 1000);
    await camera.stop();
    console.log(camera.shots.length, 'pictures');
    await gif(browser, 'dashboard', {
      width: 1200, height: 700, scale: 1.2, count: seconds * fps, fps, colors: 96,
      html: '<style>body{margin:0}img{display:block;width:1200px;height:700px}</style><img id="i">',
      draw: (p, f) => p.evaluate((src) => { document.getElementById('i').src = src; }, during(camera.shots, from + (f / fps) * 1000).src),
    });
  },

  /** A stranger opens a heavy page while the site is busy. */
  async waiting(browser) {
    await origin(7401);
    await gate('protect', 7401, 7411);
    for (const path of ROUTE.slice(0, 6)) await fetch(`http://127.0.0.1:7411${path}`).then((r) => r.text());
    const stop = swarm([7411], 14);
    await sleep(14_000);
    const size = { width: 400, height: 640 };
    let film1;
    // Strangers sometimes walk straight in. Keep the first one who is asked to wait.
    for (let n = 0; n < 12 && !film1; n++) {
      const page = await (await browser.newContext({ viewport: size, deviceScaleFactor: 1.5, bypassCSP: true })).newPage();
      const camera = film(page), from = performance.now();
      await page.goto('http://127.0.0.1:7411/ada/weather/commit/9f3c8a2b1d');
      const waited = /One moment/.test(await page.title());
      if (waited) {
        await page.waitForFunction(() => !/One moment/.test(document.title), null, { timeout: 30_000 }).catch(() => {});
        const opened = performance.now();
        await sleep(1500);
        film1 = { camera, from, opened };
        console.log('visitor', n + 1, 'waited', ((opened - from) / 1000).toFixed(1), 's');
      }
      await camera.stop();
    }
    stop();
    const fps = 14, seconds = (film1.opened - film1.from) / 1000 + 1.4;
    await gif(browser, 'waiting', {
      width: 400, height: 640, scale: 1.5, count: Math.round(seconds * fps), fps, hold: 1.5, colors: 200,
      html: '<style>body{margin:0}img{display:block;width:400px;height:640px}</style><img id="i">',
      draw: (p, f) => p.evaluate((src) => { document.getElementById('i').src = src; }, during(film1.camera.shots, film1.from + 300 + (f / fps) * 1000).src),
    });
  },

  /** `wicketgate demo` in a terminal, with the program's own output and timing. */
  async terminal(browser) {
    const lines = [], from = performance.now();
    const p = spawn(binary, ['demo', '--seconds', '30', '--dashboard', 'off']);
    let text = '';
    p.stdout.on('data', (d) => { text += d; lines.push({ at: performance.now() - from, text }); });
    await new Promise((r) => p.on('close', r));
    const took = performance.now() - from, speed = 12, fps = 10, typed = 'wicketgate demo';
    console.log(text);
    const typing = 14, count = typing + 4 + Math.round((took / 1000 / speed) * fps) + 1;
    await gif(browser, 'terminal', {
      width: 1000, height: 520, scale: 1.4, count, fps, hold: 5, colors: 32,
      html: `<style>body{margin:0;background:#000;color:#f5f5f7;font:17px/1.62 "JetBrains Mono","Cascadia Mono",Consolas,monospace}pre{margin:0;padding:34px 38px;white-space:pre-wrap;font:inherit}b{font-weight:400;color:#2997ff}i{display:inline-block;width:9px;height:20px;background:#f5f5f7;vertical-align:-4px}</style><pre id="p"></pre>`,
      draw: (page, f) => {
        const n = Math.min(typed.length, Math.round((f / typing) * typed.length)), at = (f - typing - 4) / fps * speed * 1000;
        const shown = at < 0 ? '' : ([...lines].reverse().find((l) => l.at <= at)?.text ?? '');
        return page.evaluate(({ head, shown, end }) => {
          const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;');
          document.getElementById('p').innerHTML = `<b>$</b> ${head}${shown ? '\n' + esc(shown) : ''}${end ? '' : '<i></i>'}`;
        }, { head: typed.slice(0, n), shown: f === count - 1 ? text : shown, end: f === count - 1 });
      },
    });
  },
};

const browser = await chromium.launch({ channel: 'msedge' });
try {
  await run[what](browser);
} finally {
  await browser.close();
  for (const p of running) p.kill();
  rmSync(tmp, { recursive: true, force: true });
}
process.exit(0);
