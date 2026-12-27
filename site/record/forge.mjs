// The simulated site and crowd used in the recordings. Same page costs, same two workers,
// same swarm as `wicketgate demo`, but with pages worth looking at.
import http from 'node:http';

export const cost = (p) =>
  p.startsWith('/assets/') ? 0 : p.includes('/archive/') ? 1500 : p.includes('/blame/') ? 500 : p.includes('/commit/') ? 350 : p === '/' ? 25 : 60;

const REPOS = [
  ['ada/weather', 'Forecasts for one small town'], ['grace/compiler', 'Teaching a machine to read'], ['linus/tiny-http', 'A web server in 900 lines'],
  ['margaret/orbit', 'Getting there and back'], ['barbara/atlas', 'Every map I own'], ['dennis/notes', 'Things to remember'],
];
const COMMITS = [
  ['9f3c8a2b1d', 'Round temperatures the way people say them', 'src/format.rs', ['pub fn degrees(t: f32) -> String {', '    format!("{t:.1}")', '    let t = t.round() as i32;', '    format!("{t}°")', '}']],
  ['4be71c09aa', 'Stop asking the station twice', 'src/station.rs', ['fn latest(&mut self) -> Reading {', '    self.fetch()', '    self.cached.take().unwrap_or_else(|| self.fetch())', '}']],
  ['c02d95f7e3', 'Say when the forecast is old', 'src/page.rs', ['let age = now - forecast.made;', 'if age > HOUR * 6 {', '    note("This forecast is from this morning.")', '}']],
  ['71aa3e6b48', 'Wind from the north is not negative wind', 'src/wind.rs', ['let from = degrees.rem_euclid(360.0);', 'compass(from)']],
];
const css = `*{box-sizing:border-box}body{margin:0;font:16px/1.5 "Segoe UI",system-ui,sans-serif;color:#1f2328;background:#fff}
header{display:flex;gap:10px;align-items:center;padding:14px 26px;border-bottom:1px solid #d8dee4;font-weight:600;font-size:17px}
header i{width:20px;height:20px;border-radius:6px;background:#2f6f4f;display:block}main{padding:22px 26px}h1{font-size:23px;margin:0 0 4px;letter-spacing:-.01em}
p{margin:0 0 18px;color:#59636e}ul{list-style:none;margin:0;padding:0;border:1px solid #d8dee4;border-radius:8px}li{padding:12px 16px;border-top:1px solid #d8dee4}
li:first-child{border:0}a{color:#0b62c4;text-decoration:none;font-weight:600}li span{display:block;color:#59636e;font-size:14.5px}
code,pre{font:14px/1.75 "Cascadia Mono",Consolas,monospace}.file{border:1px solid #d8dee4;border-radius:8px;overflow:hidden}.file b{display:block;padding:9px 16px;background:#f6f8fa;border-bottom:1px solid #d8dee4;font:14px "Cascadia Mono",Consolas,monospace}
pre{margin:0}pre div{padding:0 16px;white-space:pre-wrap}.add{background:#dafbe1}.del{background:#ffebe9}`;
const shell = (title, main) => `<!doctype html><html lang="en"><meta charset="utf-8"><title>${title}</title><meta name="viewport" content="width=device-width"><style>${css}</style><header><i></i>small forge</header><main>${main}</main></html>`;
const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;');

export function page(path) {
  if (path === '/') return shell('small forge', `<h1>Repositories</h1><p>Six projects, one small server.</p><ul>${REPOS.map(([r, d]) => `<li><a href="/${r}">${r}</a><span>${d}</span></li>`).join('')}</ul>`);
  const commit = COMMITS.find(([h]) => path.includes(h));
  if (commit) {
    const [h, title, file, lines] = commit;
    const mark = (l, i) => (lines.length > 2 && i === 1 && !l.startsWith('if') ? 'del' : i >= (lines.length > 2 ? 2 : 0) && l !== '}' ? 'add' : '');
    return shell(title, `<h1>${title}</h1><p>Commit <code>${h}</code></p><div class="file"><b>${file}</b><pre>${lines.map((l, i) => `<div class="${mark(l, i)}">${{ add: '+', del: '-', '': ' ' }[mark(l, i)]} ${esc(l)}</div>`).join('')}</pre></div>`);
  }
  return shell(path.slice(1), `<h1>${path.slice(1)}</h1><p>${(REPOS.find(([r]) => `/${r}` === path) || [])[1] || 'A repository'}</p><ul>${COMMITS.map(([h, t]) => `<li><a href="${path}/commit/${h}">${t}</a><span><code>${h}</code></span></li>`).join('')}</ul>`);
}
export const ROUTE = ['/', '/ada/weather', '/ada/weather/commit/9f3c8a2b1d', '/ada/weather', '/ada/weather/commit/4be71c09aa', '/', '/linus/tiny-http', '/linus/tiny-http/commit/c02d95f7e3', '/linus/tiny-http', '/linus/tiny-http/commit/71aa3e6b48', '/', '/margaret/orbit', '/margaret/orbit/commit/9f3c8a2b1d', '/margaret/orbit', '/margaret/orbit/commit/c02d95f7e3', '/', '/barbara/atlas', '/barbara/atlas/commit/4be71c09aa', '/barbara/atlas', '/barbara/atlas/commit/9f3c8a2b1d', '/', '/dennis/notes', '/dennis/notes/commit/c02d95f7e3', '/dennis/notes', '/dennis/notes/commit/71aa3e6b48', '/', '/grace/compiler', '/grace/compiler/commit/4be71c09aa'];

/** A site that can work on two pages at once. A visitor who hangs up frees their place. */
export function origin(port, workers = 2) {
  const line = [];
  let busy = 0;
  const next = () => {
    while (busy < workers && line.length) {
      const job = line.shift();
      if (job.gone) continue;
      busy++;
      let over = false;
      const free = () => { if (!over) { over = true; busy--; next(); } };
      job.free = free;
      job.timer = setTimeout(() => {
        job.res.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' }).end(page(job.path));
        free();
      }, cost(job.path));
    }
  };
  const server = http.createServer((req, res) => {
    const path = req.url.split('?')[0];
    if (path === '/favicon.ico') return res.writeHead(404).end();
    if (!cost(path)) return res.writeHead(200, { 'content-type': 'text/css' }).end('');
    const job = { path, res };
    res.on('close', () => { if (!res.writableFinished) { job.gone = true; clearTimeout(job.timer); job.free?.(); } });
    line.push(job);
    next();
  });
  return new Promise((ok) => server.listen(port, '127.0.0.1', () => ok(server)));
}

const BROWSERS = [
  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36',
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.1 Safari/605.1.15',
  'Mozilla/5.0 (X11; Linux x86_64; rv:146.0) Gecko/20100101 Firefox/146.0',
];
const any = (n) => Math.floor(Math.random() * n);
const hex = () => Array.from({ length: 32 }, () => any(16).toString(16)).join('');

/** Crawlers with a new address for every request. One in six waits its turn like a browser. */
export function swarm(ports, perSecond = 12) {
  const all = new Set();
  const ask = (port, path, headers, limit, patient, began = Date.now()) => {
    const left = limit - (Date.now() - began);
    if (left <= 0) return;
    const req = http.get({ port, host: '127.0.0.1', path, headers, agent: false }, (res) => {
      res.resume();
      if (patient && res.statusCode === 503) {
        const cookie = res.headers['set-cookie']?.[0].split(';')[0];
        const t = setTimeout(() => ask(port, path, { ...headers, ...(cookie && { cookie }) }, limit, patient, began), 1000 * Math.max(1, +res.headers['retry-after'] || 1));
        t.unref();
      }
    });
    all.add(req);
    const t = setTimeout(() => req.destroy(), left);
    req.on('error', () => {}).on('close', () => { clearTimeout(t); all.delete(req); });
  };
  const timer = setInterval(() => {
    const [owner, repo] = REPOS[any(6)][0].split('/');
    const kind = any(20), path = `/${owner}/${repo}/${kind < 12 ? `commit/${hex()}` : kind < 17 ? `blame/${hex()}/src/main.rs` : `archive/${hex()}.tar.gz`}`;
    const headers = { host: 'forge.example', 'user-agent': BROWSERS[any(3)], accept: 'text/html,*/*;q=0.8', 'x-forwarded-for': `${11 + any(180)}.${any(256)}.${any(256)}.${1 + any(254)}` };
    const patient = any(6) === 0;
    for (const p of ports) ask(p, path, headers, 10_000, patient);
  }, 1000 / perSecond);
  return () => { clearInterval(timer); for (const r of all) r.destroy(); };
}
