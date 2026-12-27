// Makes the promo picture and the website's link preview: node make.mjs
// tickets.png comes from site/tickets: node render.mjs promo <folder>
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
const here = dirname(fileURLToPath(import.meta.url)), root = join(here, '../..');
const { chromium } = createRequire(join(root, 'site/record/package.json'))('playwright-core');
const browser = await chromium.launch({ channel: 'msedge' });
for (const [name, width, height, scale, out] of [['promo', 1200, 1200, 2, join(here, 'wicketgate-promo.png')], ['card', 1200, 630, 1, join(root, 'site/public/media/card.png')]]) {
  const page = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: scale });
  await page.goto(pathToFileURL(join(here, `${name}.html`)).href);
  await page.evaluate(() => document.fonts.ready);
  await page.screenshot({ path: out });
}
await browser.close();
