// One picture of one place on the website: node shot.mjs <address> <file> <css selector> [phone] [wait ms] [js to run first]
import { chromium } from 'playwright-core';
const [url, out, at, size = 'desk', wait = '1500', first = ''] = process.argv.slice(2);
const phone = size === 'phone';
const browser = await chromium.launch({ channel: 'msedge' });
const page = await browser.newPage({ viewport: phone ? { width: 390, height: 844 } : { width: 1440, height: 900 }, isMobile: phone, hasTouch: phone });
page.on('pageerror', (e) => console.log('error:', e.message));
await page.goto(url, { waitUntil: 'load' });
await page.evaluate((q) => window.scrollTo({ top: document.querySelector(q).getBoundingClientRect().top + scrollY - 70, behavior: 'instant' }), at);
if (first) await page.evaluate(first);
await page.waitForTimeout(+wait);
await page.screenshot({ path: out });
await browser.close();
