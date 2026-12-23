'use strict';
const $ = (id) => document.getElementById(id);
const nf = new Intl.NumberFormat('en');
const pct = (x) => (x > 0 && x < 0.01 ? '<1%' : `${Math.round(x * 100)}%`);
const time = (ms) => (ms < 1 ? '<1 ms' : ms < 995 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(1)} s`);
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);

// Lanes as people think of them. The order never changes, so neither do the colours.
const GROUPS = [
  { key: 'people', name: 'Returning visitors', lanes: ['regular', 'newcomer'] },
  { key: 'strangers', name: 'Strangers let in', lanes: ['stranger', 'open'] },
  { key: 'bots', name: 'Known bots let in', lanes: ['search', 'assistant', 'collector', 'impostor'], square: true },
  { key: 'held', name: 'Told to wait or refused', lanes: [] },
];
const LOGO = {
  Googlebot: 'google', GoogleOther: 'google', 'agent.bot.goog': 'google', Bingbot: 'bing', DuckDuckBot: 'duckduckgo', Applebot: 'apple',
  'OAI-SearchBot': 'openai', 'ChatGPT-User': 'openai', GPTBot: 'openai', 'chatgpt.com': 'openai', 'Claude-User': 'claude', 'Claude-SearchBot': 'claude',
  ClaudeBot: 'claude', PerplexityBot: 'perplexity', 'Perplexity-User': 'perplexity', 'MistralAI-User': 'mistral', Meta: 'meta', Bytespider: 'bytedance',
  Amazonbot: 'aws', PetalBot: 'huawei', YandexBot: 'yandex', SemrushBot: 'semrush',
};
const ROBOT = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 8V4M5 8h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2zM9 13v2M15 13v2"/></svg>';
const PROOF = {
  proven: ['good', '✓ address checks out'], signed: ['good', '✓ signature checks out'],
  unproven: ['soft', 'cannot be checked'], false: ['bad', '✕ not who it says'],
};
const VERDICT = { admit: 'let in', wait: 'wait', refuse: 'refused' };
const css = (name) => getComputedStyle(document.documentElement).getPropertyValue(`--${name}`).trim();

let state = null;

/** One point of history, in the four groups. */
function grouped(p) {
  const at = (lane) => p.admitted[state.lanes.indexOf(lane)] || 0;
  const g = GROUPS.map((x) => x.lanes.reduce((n, l) => n + at(l), 0));
  g[3] = p.waited + p.refused;
  return g;
}

function headline() {
  const recent = state.history.slice(-10).map(grouped);
  const per = (i) => recent.reduce((n, g) => n + g[i], 0) / recent.length;
  const [people, strangers, bots, held] = [0, 1, 2, 3].map(per);
  const all = people + strangers + bots + held;
  const observing = state.mode === 'observe';
  const rate = (x) => (x >= 10 ? nf.format(Math.round(x)) : x.toFixed(1).replace(/\.0$/, ''));
  let h, d;
  if (all < 0.05) {
    h = 'Nobody is at the gate.';
    d = 'Requests appear here as soon as they arrive.';
  } else if (held < 0.1) {
    h = 'All quiet. Everyone walks straight in.';
    d = `${rate(all)} requests a second, and the site has time for all of them.`;
  } else if (observing) {
    h = `${pct(held / all)} of requests would be waiting now.`;
    d = 'This is only a preview: in observe mode everything still goes through to your site. Switch to protect mode to make it real.';
  } else {
    h = `Holding back ${rate(held)} requests a second.`;
    d = `They want more of the site’s time than there is. ${rate(people + strangers + bots)} a second still get through, returning visitors first.`;
  }
  if ($('headline').textContent !== h) $('headline').textContent = h;
  if ($('detail').textContent !== d) $('detail').textContent = d;
}

function tiles() {
  const sum = (lanes, k) => lanes.reduce((n, l) => n + state.totals[state.lanes.indexOf(l)][k], 0);
  const last = state.history.filter((p) => p.latency_ms !== null).slice(-10);
  const lat = last.length ? last.reduce((n, p) => n + p.latency_ms, 0) / last.length : null;
  const busy = state.history.slice(-10).reduce((n, p) => n + p.used_ms, 0) / 10000 / state.capacity;
  const held = state.lanes.reduce((n, l) => n + sum([l], 'waited') + sum([l], 'refused'), 0);
  const items = [
    [pct(Math.min(1, busy)), `of the site’s time in use. The gate aims for ${pct(state.target)} on average`, state.origin_level],
    [lat === null ? '–' : time(lat), 'average answer in the last ten seconds'],
    [nf.format(held), `requests ${state.mode === 'observe' ? 'that would have been' : ''} held back since the start`],
    [state.addresses ? pct(state.addresses_brief / state.addresses) : '–', `of ${nf.format(state.addresses)} addresses made only one or two requests. A limit per address never sees them`],
  ];
  $('tiles').innerHTML = items.map(([b, s]) => `<div class="tile"><b>${b}</b><span>${s}</span></div>`).join('');
  $('tiles').firstChild.insertAdjacentHTML('beforeend',
    `<div class="level" role="img" aria-label="Budget left: ${pct(state.origin_level)}"><i style="width:${(state.origin_level * 100).toFixed(1)}%"></i></div><span>${pct(state.origin_level)} of the budget left</span>`);
}

let W = 520;
const H = 190, PAD = { l: 34, r: 4, t: 8, b: 22 };
const nice = (max) => {
  const p = 10 ** Math.floor(Math.log10(max || 1));
  return [1, 2, 2.5, 5, 10].map((m) => m * p).find((v) => v >= max) || 10 * p;
};
function frame(max, label) {
  const y = (v) => PAD.t + (1 - v / max) * (H - PAD.t - PAD.b);
  const lines = [0, max / 2, max].map((v) =>
    `<line x1="${PAD.l}" x2="${W - PAD.r}" y1="${y(v)}" y2="${y(v)}" stroke="var(--${v ? 'line' : 'axis'})"/><text x="${PAD.l - 7}" y="${y(v) + 4}" text-anchor="end">${label(v)}</text>`).join('');
  const ticks = [[0, '90 s ago'], [0.5, '45 s'], [1, 'now']].map(([f, t]) =>
    `<text x="${PAD.l + f * (W - PAD.l - PAD.r)}" y="${H - 4}" text-anchor="${f ? (f === 1 ? 'end' : 'middle') : 'start'}">${t}</text>`).join('');
  return { y, base: lines + ticks };
}

function rateChart() {
  W = Math.max(260, $('rate').clientWidth);
  // Three seconds a bar: wide enough to see and to point at.
  const bars = [];
  for (let i = 0; i < state.history.length; i += 3) {
    const g = state.history.slice(i, i + 3).map(grouped);
    bars.push([0, 1, 2, 3].map((k) => g.reduce((n, x) => n + x[k], 0) / g.length));
  }
  const max = nice(Math.max(4, ...bars.map((b) => b.reduce((a, x) => a + x, 0))));
  const { y, base } = frame(max, (v) => nf.format(v));
  const step = (W - PAD.l - PAD.r) / bars.length;
  const body = bars.map((b, i) => {
    let sum = 0;
    const x = PAD.l + i * step + 1, w = step - 2;
    const top = b.reduce((t, v, k) => (v > 0 ? k : t), -1);
    const segs = b.map((v, k) => {
      if (!v) return '';
      const y1 = y(sum), y0 = y(sum += v);
      const h = Math.max(1, y1 - y0 - (k === top ? 0 : 1.5)), r = k === top ? Math.min(4, h, w / 2) : 0;
      const t = y1 - h;
      return `<path d="M${x} ${y1}V${t + r}q0 ${-r} ${r} ${-r}h${w - 2 * r}q${r} 0 ${r} ${r}V${y1}z" fill="var(--${GROUPS[k].key})"/>`;
    }).join('');
    return `${segs}<rect data-i="${i}" x="${x - 1}" y="${PAD.t}" width="${step}" height="${H - PAD.t - PAD.b}" fill="transparent"/>`;
  }).join('');
  $('rate').innerHTML = `<svg viewBox="0 0 ${W} ${H}" role="img" aria-label="Requests per second over the last 90 seconds, by group">${base}${body}</svg>`;
  tip($('rate'), (i) => {
    const ago = 90 - (i + 1) * 3;
    return `${ago ? `${ago} s ago` : 'now'}<br>` + GROUPS.map((g, k) => `${key(g)}${g.name}: ${bars[i][k].toFixed(1)}/s`).reverse().join('<br>');
  });
  if (!$('rate-table').hidden) {
    $('rate-table').innerHTML = `<table><thead><tr><th>Seconds ago</th>${GROUPS.map((g) => `<th class="n">${g.name}</th>`).join('')}</tr></thead><tbody>${bars
      .map((b, i) => `<tr><td>${90 - (i + 1) * 3}</td>${b.map((v) => `<td class="n">${v.toFixed(1)}</td>`).join('')}</tr>`).reverse().join('')}</tbody></table>`;
  }
}

function latencyChart() {
  W = Math.max(260, $('latency').clientWidth);
  const pts = [];
  for (let i = 0; i < state.history.length; i += 3) {
    const l = state.history.slice(i, i + 3).map((p) => p.latency_ms).filter((x) => x !== null);
    pts.push(l.length ? l.reduce((a, x) => a + x, 0) / l.length : null);
  }
  const max = nice(Math.max(20, ...pts.filter((p) => p !== null)));
  const { y, base } = frame(max, (v) => (max >= 1000 ? `${v / 1000}s` : `${v}`));
  const step = (W - PAD.l - PAD.r) / pts.length;
  const x = (i) => PAD.l + (i + 0.5) * step;
  let d = '', pen = false;
  pts.forEach((p, i) => {
    if (p === null) { pen = false; return; }
    d += `${pen ? 'L' : 'M'}${x(i).toFixed(1)} ${y(p).toFixed(1)}`;
    pen = true;
  });
  const lone = pts.map((p, i) => (p !== null && (pts[i - 1] ?? null) === null && (pts[i + 1] ?? null) === null ? `<circle cx="${x(i)}" cy="${y(p)}" r="3" fill="var(--people)"/>` : '')).join('');
  const hits = pts.map((_, i) => `<rect data-i="${i}" x="${x(i) - step / 2}" y="${PAD.t}" width="${step}" height="${H - PAD.t - PAD.b}" fill="transparent"/>`).join('');
  $('latency').innerHTML = `<svg viewBox="0 0 ${W} ${H}" role="img" aria-label="Average time until the site answers, over the last 90 seconds">${base}<path d="${d}" fill="none" stroke="var(--people)" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>${lone}${hits}</svg>`;
  tip($('latency'), (i) => {
    const ago = 90 - (i + 1) * 3;
    return `${ago ? `${ago} s ago` : 'now'}: ${pts[i] === null ? 'no answers' : time(pts[i])}`;
  });
}

const key = (g) => `<i class="key${g.square ? ' sq' : ''}" style="background:var(--${g.key})"></i>`;

let tipFor = null;
function tip(el, text) {
  el.onpointermove = (e) => {
    const i = e.target.dataset && e.target.dataset.i;
    if (i === undefined) return el.onpointerleave();
    tipFor = [text, +i];
    const t = $('tip');
    t.innerHTML = text(+i);
    t.hidden = false;
    const b = t.getBoundingClientRect();
    t.style.left = `${Math.max(8, Math.min(innerWidth - b.width - 8, e.clientX - b.width / 2))}px`;
    t.style.top = `${Math.max(8, e.clientY - b.height - 14)}px`;
  };
  el.onpointerleave = () => { $('tip').hidden = true; };
}

function tables() {
  // Time spent queueing on a crowded site is not work, so count pages at what one costs.
  const work = (s) => s.hits * s.each_ms;
  const all = state.shapes.reduce((n, s) => n + work(s), 0) || 1;
  $('shapes').innerHTML = [...state.shapes].sort((a, b) => work(b) - work(a)).map((s) => {
    const share = work(s) / all;
    return `<tr><td class="path">${esc(s.label)}</td><td class="n">${nf.format(s.hits)}</td><td class="n"${s.measured ? '' : ' title="A guess: the site has been too crowded to measure this page"'}>${s.measured ? '' : '~'}${time(s.each_ms)}</td><td><div class="share"><i style="width:${(share * 78).toFixed(1)}%"></i><span>${pct(share)}</span></div></td><td class="n">${pct(s.anonymous_ms / (s.total_ms || 1))}</td></tr>`;
  }).join('') || '<tr><td class="empty" colspan="5">Nothing yet. Costs are learned from the first answers.</td></tr>';
  $('bots').innerHTML = state.bots.map(({ name, bot }) => {
    const [cls, text] = PROOF[bot.proof] || PROOF.unproven;
    return `<tr><td><span class="bot">${LOGOS[LOGO[name]] || ROBOT}${esc(name)}</span></td><td class="${cls}">${text}</td><td class="n">${nf.format(bot.admitted)} in</td><td class="n soft">${nf.format(bot.waited + bot.refused)} held</td></tr>`;
  }).join('') || '<tr><td class="empty">No request has called itself a bot. Crawlers in disguise count as strangers.</td></tr>';
  $('recent').innerHTML = state.recent.map((e) => {
    const g = e.verdict !== 'admit' ? GROUPS[3] : GROUPS.find((x) => x.lanes.includes(e.lane));
    return `<tr><td><span class="verdict">${key(g)}${VERDICT[e.verdict]}</span></td><td class="path" title="${esc(e.path)}">${esc(e.path)}</td><td class="n soft">${time(e.cost_ms)}</td><td class="why">${esc(e.why)}</td></tr>`;
  }).join('') || '<tr><td class="empty">Nothing yet.</td></tr>';
}

function cache() {
  const c = state.cache;
  $('cache-card').hidden = !c;
  if (!c) return;
  const total = c.hits + c.stale_hits + c.misses;
  $('cache-summary').textContent = total ? `${pct((c.hits + c.stale_hits) / total)} served without asking your site` : 'Nothing asked for yet.';
  const used = c.budget_bytes ? c.used_bytes / c.budget_bytes : 0;
  $('cache-level').style.width = `${Math.min(100, used * 100).toFixed(1)}%`;
  $('cache-used').textContent = `${nf.format(c.entries)} page${c.entries === 1 ? '' : 's'} held, ${pct(used)} of the budget`;
}

function decoys() {
  const d = state.decoys;
  const served = Object.values(d.served).reduce((a, n) => a + n, 0);
  $('decoy-summary').innerHTML = served
    ? `${nf.format(served)} decoy${served === 1 ? '' : 's'} served, ${d.caught ? `<b class="bad">${nf.format(d.caught)} attacker${d.caught === 1 ? '' : 's'} caught</b> using one` : 'none reused yet'}.`
    : 'No decoys served yet.';
  $('decoy-leaks').hidden = !d.leaks.length;
  $('decoy-ok').hidden = !!d.leaks.length;
  if (d.leaks.length) $('decoy-leaks').innerHTML = `Your site itself answers at these paths — nobody needs to crawl for this, it is already public: ${d.leaks.map(([p, s]) => `<span class="path">${esc(p)}</span> (${s})`).join(', ')}`;
  $('decoy-recent').innerHTML = d.recent.map((e) => `<tr><td>${esc(e.kind)}</td><td class="path">${esc(e.path)}</td><td class="n soft">${time((Date.now() / 1000 - e.at) * 1000)} ago</td></tr>`).join('') || '<tr><td class="empty" colspan="3">No decoy has been hit yet.</td></tr>';
}

/* The gate itself: one dot per request. */
const still = matchMedia('(prefers-reduced-motion: reduce)');
const dots = [];
let queue = [], held = 0;
function feed() {
  const p = state.history[state.history.length - 1];
  if (!p) return;
  const g = grouped(p), total = g.reduce((a, x) => a + x, 0), scale = Math.min(1, 70 / (total || 1));
  queue = [];
  g.forEach((n, k) => {
    for (let i = 0; i < Math.round(n * scale); i++) queue.push({ k, at: performance.now() + Math.random() * 1000 });
  });
  held = g[3];
}
function draw(now) {
  const c = $('flow'), r = devicePixelRatio || 1, w = c.clientWidth, h = c.clientHeight;
  if (c.width !== Math.round(w * r)) { c.width = Math.round(w * r); c.height = h * r; }
  const x = c.getContext('2d');
  x.setTransform(r, 0, 0, r, 0, 0);
  x.clearRect(0, 0, w, h);
  const mid = w * 0.56, road = 92, ink = css('ink'), soft = css('soft'), line = css('line');
  x.fillStyle = line;
  x.fillRect(0, road + 34, mid - 46, 1);
  x.fillRect(mid + 46, road + 34, w - mid - 46, 1);
  while (queue.length && queue.some((q) => q.at <= now)) {
    const i = queue.findIndex((q) => q.at <= now);
    const { k } = queue.splice(i, 1)[0];
    if (dots.length < 500) dots.push({ k, t: now, y: road + (Math.random() - 0.5) * 48, v: 0.85 + Math.random() * 0.3, dx: Math.random(), dy: Math.random() });
  }
  for (let i = dots.length - 1; i >= 0; i--) {
    const d = dots[i], age = ((now - d.t) / 1000) * d.v;
    let px, py, alpha = 1;
    const reach = mid - 58;
    if (d.k === 3) {
      // Held back: they stop at the gate, then settle in the waiting row below.
      const walk = Math.min(1, age / 1.6), fall = Math.max(0, Math.min(1, (age - 1.6) / 0.7)), ease = 1 - (1 - fall) ** 3;
      const sx = reach * walk - d.dx * 16, tx = reach - d.dx * Math.min(reach * 0.72, 420);
      px = sx + (tx - sx) * ease;
      py = d.y + (road + 62 + d.dy * 34 - d.y) * ease;
      alpha = age > 4.6 ? Math.max(0, 1 - (age - 4.6)) : 1;
      if (age > 5.6) { dots.splice(i, 1); continue; }
    } else {
      const f = age / 2.6;
      if (f > 1) { dots.splice(i, 1); continue; }
      px = f * w;
      // The door is narrow: paths draw together at the gate.
      const near = Math.exp(-(((px - mid) / 74) ** 2));
      py = d.y + (road + 10 - d.y) * near;
      alpha = Math.min(1, f * 10, (1 - f) * 7);
    }
    x.globalAlpha = alpha;
    x.fillStyle = css(GROUPS[d.k].key);
    x.beginPath();
    if (GROUPS[d.k].square) x.roundRect(px - 4, py - 4, 8, 8, 2); else x.arc(px, py, 4.2, 0, 7);
    x.fill();
  }
  x.globalAlpha = 1;
  // A castle gate, with the small door standing open.
  x.lineWidth = 2.5;
  x.strokeStyle = ink;
  x.fillStyle = css('page');
  x.beginPath();
  x.moveTo(mid - 44, road + 35);
  x.lineTo(mid - 44, road - 22);
  x.ellipse(mid, road - 22, 44, 46, 0, Math.PI, 0);
  x.lineTo(mid + 44, road + 35);
  x.globalAlpha = 0.9;
  x.stroke();
  x.globalAlpha = 1;
  x.beginPath();
  x.moveTo(mid - 17, road + 35);
  x.lineTo(mid - 17, road + 2);
  x.arc(mid, road + 2, 17, Math.PI, 0);
  x.lineTo(mid + 17, road + 35);
  x.strokeStyle = css('people');
  x.stroke();
  x.font = '13px Inter, sans-serif';
  x.fillStyle = soft;
  x.textAlign = 'left';
  x.fillText('Arriving', 0, 20);
  x.textAlign = 'right';
  x.fillText('Your site', w, 20);
  if (held > 0) {
    x.textAlign = 'left';
    x.fillText(state && state.mode === 'observe' ? 'Would be waiting' : 'Waiting outside', 0, h - 14);
  }
  if (!still.matches) requestAnimationFrame(draw);
}

$('legend').innerHTML = GROUPS.map((g) => `<li>${key(g)}${g.name}</li>`).join('');
$('as-table').onclick = (e) => {
  const open = $('rate-table').hidden;
  $('rate-table').hidden = !open;
  e.target.setAttribute('aria-expanded', open);
  e.target.textContent = open ? 'Hide table' : 'Show as table';
  if (state) rateChart();
};

async function tick() {
  try {
    const r = await fetch('/api/state', { cache: 'no-store' });
    state = await r.json();
  } catch {
    $('headline').textContent = 'Wicketgate has stopped.';
    $('detail').textContent = 'This page reconnects by itself.';
    return setTimeout(tick, 2000);
  }
  $('mode').textContent = state.mode === 'protect' ? 'Protecting' : 'Observing only';
  $('mode').classList.toggle('on', state.mode === 'protect');
  $('where').textContent = `in front of ${state.upstream.replace('http://', '')}`;
  $('warning').hidden = !state.warning;
  $('warning').textContent = state.warning || '';
  headline();
  tiles();
  rateChart();
  latencyChart();
  tables();
  cache();
  decoys();
  feed();
  if (still.matches) draw(performance.now());
  setTimeout(tick, 1000);
}
tick();
requestAnimationFrame(draw);
