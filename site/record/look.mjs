// Takes pictures of the finished website, for checking it by eye: node look.mjs <address> <folder> [phone]
import { chromium } from 'playwright-core';
const [url, out, size = 'desk'] = process.argv.slice(2);
const phone = size === 'phone';
const browser = await chromium.launch({ channel: 'msedge' });
const page = await browser.newPage({ viewport: phone ? { width: 390, height: 844 } : { width: 1440, height: 900 }, deviceScaleFactor: 1, isMobile: phone, hasTouch: phone });
page.on('console', (m) => m.type() === 'error' && console.log('console:', m.text()));
page.on('pageerror', (e) => console.log('error:', e.message));
page.on('requestfailed', (r) => console.log('failed:', r.url(), r.failure()?.errorText));
page.on('response', (r) => r.status() >= 400 && console.log(r.status(), r.url()));
await page.goto(url, { waitUntil: 'load' });
await page.waitForTimeout(1500);
const high = await page.evaluate(() => document.documentElement.scrollHeight);
const step = phone ? 760 : 800;
let n = 0;
for (let y = 0; y < high; y += step) {
  await page.evaluate((y) => window.scrollTo({ top: y, behavior: 'instant' }), y);
  await page.waitForTimeout(1100);
  await page.screenshot({ path: `${out}/${size}-${String(n++).padStart(2, '0')}.png` });
}
console.log(size, 'height', high, 'pictures', n, 'overflow', await page.evaluate(() => document.documentElement.scrollWidth - innerWidth));
await browser.close();
