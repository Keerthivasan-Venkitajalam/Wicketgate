const $ = (id) => document.getElementById(id);
const all = (q, el = document) => [...el.querySelectorAll(q)];
const still = matchMedia('(prefers-reduced-motion: reduce)');
const icon = (name) => `<svg aria-hidden="true"><use href="#${name}"/></svg>`;
const REPO = 'https://github.com/Keerthivasan-Venkitajalam/Wicketgate';
document.documentElement.classList.add('js');

// Things rise into place the first time they are seen.
const seen = new IntersectionObserver((es) => es.forEach((e) => { if (e.isIntersecting) { e.target.classList.add('in'); seen.unobserve(e.target); } }), { rootMargin: '0px 0px -8% 0px' });
all('h2,.lead,.tile,.steps>li,.receipts article,.walls li,.facts>div,.setup li,.big-say,.stages,.crowds,.mid,.reel').forEach((el) => { if (!el.closest('.hero')) { el.classList.add('rise'); seen.observe(el); } });

/* The tickets: one picture for every step of the scroll. */
{
  const canvas = $('tickets'), c = canvas.getContext('2d'), hero = $('hero'), N = 48, frames = [];
  let shown = -1;
  const load = (i) => new Promise((ok) => { const im = new Image(); im.onload = () => { frames[i] = im; ok(); }; im.onerror = ok; im.src = `media/tickets/${String(i).padStart(2, '0')}.webp`; });
  const draw = () => {
    const r = hero.getBoundingClientRect(), room = r.height - innerHeight;
    const want = still.matches || room <= 0 ? 0 : Math.round(Math.min(1, Math.max(0, -r.top / room)) * (N - 1));
    // Until everything has arrived, the nearest picture will do.
    let at = -1;
    for (let d = 0; d < N && at < 0; d++) at = frames[want - d] ? want - d : frames[want + d] ? want + d : -1;
    if (at >= 0 && at !== shown) { c.drawImage(frames[at], 0, 0); shown = at; }
  };
  load(0).then(async () => {
    draw();
    if (still.matches || navigator.connection?.saveData) return;
    // Every eighth first, then the ones between.
    const order = [...Array(N).keys()].slice(1).sort((a, b) => (a % 8 ? 1 : 0) - (b % 8 ? 1 : 0) || (a % 4 ? 1 : 0) - (b % 4 ? 1 : 0) || a - b);
    const next = async () => { while (order.length) { await load(order.shift()); draw(); } };
    await Promise.all([next(), next(), next(), next()]);
  });
  addEventListener('scroll', () => requestAnimationFrame(draw), { passive: true });
  addEventListener('resize', draw);
}

/* The film runs silently while it is in view. The button starts it from the beginning, with sound. */
{
  const reel = document.getElementById('reel'), film = reel.querySelector('video'), play = reel.querySelector('button');
  let asked = false;
  film.controls = false; play.hidden = false;
  const start = () => { asked = true; play.hidden = true; film.loop = false; film.muted = false; film.controls = true; film.currentTime = 0; film.play(); film.focus(); };
  play.addEventListener('click', start);
  film.addEventListener('click', () => { if (!asked) start(); });
  if (!still.matches && !navigator.connection?.saveData) {
    film.muted = true; film.loop = true;
    new IntersectionObserver(([e]) => { if (asked) return; if (e.isIntersecting) film.play().catch(() => {}); else film.pause(); }, { threshold: 0.4 }).observe(film);
  }
}

/* The bar goes dark while it is over the dark section. */
{
  const bar = $('bar'), live = $('live');
  const look = () => { const r = live.getBoundingClientRect(); bar.classList.toggle('night', r.top < 28 && r.bottom > 28); };
  addEventListener('scroll', () => requestAnimationFrame(look), { passive: true });
  look();
}

/* The statement lights up word by word. */
if (!still.matches) {
  const p = $('lit');
  p.innerHTML = p.textContent.split(' ').map((w) => `<span>${w}</span>`).join(' ');
  const words = all('span', p);
  const light = () => {
    const r = p.getBoundingClientRect(), t = (innerHeight * 0.86 - r.top) / (innerHeight * 0.5 + r.height * 0.4);
    words.forEach((w, i) => w.style.setProperty('--o', Math.min(1, Math.max(0.16, t * words.length - i)).toFixed(2)));
  };
  addEventListener('scroll', () => requestAnimationFrame(light), { passive: true });
  light();
}

/* Recordings play when they come into view, and every one can be stopped. */
{
  const near = new IntersectionObserver((es) => es.forEach((e) => { if (e.isIntersecting) { e.target.start(); near.unobserve(e.target); } }), { rootMargin: '200px' });
  all('img[data-gif]').forEach((img) => {
    const png = img.getAttribute('src'), b = document.createElement('button');
    let on = false;
    const set = (play) => {
      on = play;
      img.src = play ? img.dataset.gif : png;
      b.innerHTML = icon(play ? 'pause' : 'play');
      b.setAttribute('aria-label', play ? 'Pause this recording' : 'Play this recording');
    };
    b.type = 'button'; b.className = 'round'; b.onclick = () => set(!on);
    set(false);
    img.after(b);
    img.start = () => set(true);
    if (!still.matches) near.observe(img);
  });
}

/* Groups of buttons where one is chosen. Arrow keys move, like in any radio group. */
function choose(group, then) {
  const buttons = all('[role=radio]', group);
  const pick = (b, focus) => {
    buttons.forEach((x) => { x.setAttribute('aria-checked', x === b); x.tabIndex = x === b ? 0 : -1; });
    if (focus) b.focus();
    then(b);
  };
  buttons.forEach((b, i) => {
    b.tabIndex = i ? -1 : 0;
    b.onclick = () => pick(b);
    b.onkeydown = (e) => {
      const d = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
      if (d) { e.preventDefault(); pick(buttons[(i + d + buttons.length) % buttons.length], true); }
    };
  });
}

all('.code').forEach((box) => {
  const b = document.createElement('button');
  b.type = 'button'; b.className = 'copy'; b.textContent = 'Copy';
  b.onclick = async () => {
    try { await navigator.clipboard.writeText(box.querySelector('code').textContent); b.textContent = 'Copied'; } catch { b.textContent = 'Select it'; }
    setTimeout(() => { b.textContent = 'Copy'; }, 1600);
  };
  box.append(b);
});

const seconds = (s) => (Number.isFinite(s) ? `${s.toFixed(1)} s` : '–');
const middle = (v) => [...v].sort((a, b) => a - b)[Math.floor(v.length / 2)];

/* The gate itself. engine.wasm holds wicketgate-core, the engine the proxy runs on. */
async function live() {
  const { instance } = await WebAssembly.instantiate(await (await fetch('engine.wasm')).arrayBuffer(), {});
  const x = instance.exports;
  const read = (stage, at) => new Float32Array(x.memory.buffer, at, x.length(stage));
  const BLUE = '#2997ff', GREY = '#6e6e73', SOFT = '#86868b';
  let rate = 12, patient = 6, on = true, visible = false, last = 0;
  const seed = 1 + Math.floor(Math.random() * 1e6);
  const stages = [0, 1].map((gate) => ({ gate, at: x.create(seed, gate, rate, patient), canvas: $(`c${gate}`), dots: new Map(), seats: new Map(), gap: 20 }));

  function place(s, now, dt) {
    const { canvas, dots, seats } = s, r = Math.min(2, devicePixelRatio || 1), w = canvas.clientWidth, h = canvas.clientHeight;
    if (canvas.width !== Math.round(w * r)) { canvas.width = Math.round(w * r); canvas.height = Math.round(h * r); }
    const c = canvas.getContext('2d');
    c.setTransform(r, 0, 0, r, 0, 0);
    c.clearRect(0, 0, w, h);
    const seen = read(s.at, x.look(s.at)), top = 92, wall = Math.round(h * 0.56);
    let line = 0;
    for (let i = 0; i < seen.length; i += 5) if (seen[i + 2] === 2 || seen[i + 2] === 1) line++;
    // A longer line moves closer together, like people do.
    const room = (s.gate ? wall - 30 : h) - top - 8, want = Math.min(26, Math.max(9, Math.sqrt((w * room) / Math.max(1, line * 1.12))));
    s.gap += (want - s.gap) * Math.min(1, dt * 3);
    const cols = Math.max(4, Math.floor((w - 16) / s.gap));
    const queue = (n) => { const row = Math.floor(n / cols), k = n % cols; return [row % 2 ? 12 + (w - 24 - (cols - 1) * s.gap) + k * s.gap : w - 12 - k * s.gap, top + row * s.gap]; };
    const site = (k) => [w - 20 - k * 34, 34];
    const waiting = seen.length && [...Array(seen.length / 5).keys()].filter((i) => seen[i * 5 + 2] === 1).length;

    for (const d of dots.values()) d.here = false;
    for (let i = 0; i < seen.length; i += 5) {
      const [id, who, where, n] = [seen[i], seen[i + 1], seen[i + 2], seen[i + 3]];
      let d = dots.get(id);
      if (where > 4) {
        if (d && who > 0) { d.end = where === 5 ? 'page' : 'left'; d.here = true; if (where === 5) [d.tx, d.ty] = [w + 14, 34]; else d.ty += 26; }
        continue;
      }
      if (who === 0 && !seats.has(id)) seats.set(id, seats.size);
      let t;
      if (where === 4) t = [12 + seats.get(id) * 23, 34];
      else if (where === 3) t = site(n);
      else if (where === 2) t = queue(n);
      else if (where === 1) t = queue(n + line - waiting);
      else t = [14 + (((id * 0.754877) % 1) * (w - 28)), wall + 46 + (((id * 0.569840) % 1) * (h - wall - 62))];
      if (!d) { d = { x: t[0], y: t[1] + 24, a: 0, who }; if (where === 0) d.y = h + 10; dots.set(id, d); }
      Object.assign(d, { tx: t[0], ty: t[1], here: true, where });
    }
    const ease = 1 - Math.exp(-dt * 15);
    c.font = `13px ${getComputedStyle(document.body).fontFamily}`;
    c.fillStyle = SOFT; c.textAlign = 'left'; c.fillText('Reading', 6, 14);
    c.textAlign = 'right'; c.fillText('The site', w - 4, 14);
    c.strokeStyle = '#2c2c2e'; c.lineWidth = 2;
    for (let k = 0; k < 8; k++) { c.beginPath(); c.arc(12 + k * 23, 34, 8, 0, 7); c.stroke(); }
    c.strokeStyle = '#f5f5f7';
    for (const k of [0, 1]) { c.beginPath(); c.arc(...site(k), 13, 0, 7); c.stroke(); }
    c.fillStyle = SOFT; c.textAlign = 'left';
    c.fillText(line ? `${line} in line` : 'No line', 6, 70);
    if (s.gate) {
      const g = w - 46;
      c.strokeStyle = '#3a3a3c'; c.beginPath(); c.moveTo(0, wall); c.lineTo(g - 26, wall); c.moveTo(g + 26, wall); c.lineTo(w, wall); c.stroke();
      c.strokeStyle = '#f5f5f7'; c.beginPath(); c.moveTo(g - 24, wall + 1); c.lineTo(g - 24, wall - 24); c.arc(g, wall - 24, 24, Math.PI, 0); c.lineTo(g + 24, wall + 1); c.stroke();
      c.fillStyle = BLUE; c.beginPath(); c.moveTo(g - 9, wall + 1); c.lineTo(g - 9, wall - 12); c.arc(g, wall - 12, 9, Math.PI, 0); c.lineTo(g + 9, wall + 1); c.fill();
      c.fillStyle = SOFT; c.fillText('Asked to wait', 6, wall + 24);
    }
    // People on top, so nobody has to look for them.
    const order = [...dots].sort((a, b) => b[1].who - a[1].who);
    for (const [id, d] of order) {
      if (!d.here && !d.end) d.end = 'left';
      d.x += (d.tx - d.x) * ease; d.y += (d.ty - d.y) * ease;
      d.a += ((d.end ? 0 : 1) - d.a) * (d.end ? ease * 0.45 : ease);
      if (d.end && d.a < 0.03) { dots.delete(id); continue; }
      c.globalAlpha = d.a; c.fillStyle = d.who ? GREY : BLUE;
      c.beginPath(); c.arc(d.x, d.y, d.who ? Math.min(5.5, s.gap * 0.3) : 7, 0, 7); c.fill();
    }
    c.globalAlpha = 1;
  }

  const show = () => stages.forEach((s) => {
    const t = read(s.at, x.tally(s.at, 20_000));
    $(`t${s.gate}`).textContent = seconds(t[0]);
    $(`p${s.gate}`).textContent = t[2];
  });
  let lastShown = 0;
  function frame(now) {
    if (!visible) return;
    const dt = Math.min(0.1, (now - last) / 1000 || 0.016);
    last = now;
    // Twice as fast as life.
    if (on) stages.forEach((s) => x.advance(s.at, Math.max(1, Math.round(dt * 2000))));
    stages.forEach((s) => place(s, now, dt));
    if (now - lastShown > 250) { show(); lastShown = now; }
    if (on) requestAnimationFrame(frame);
  }
  const go = () => { last = performance.now(); requestAnimationFrame(frame); };
  // Both begin a few seconds in, when there is something to see.
  stages.forEach((s) => x.advance(s.at, 14_000));
  new IntersectionObserver(([e]) => { const was = visible; visible = e.isIntersecting; if (visible && !was) go(); }, { rootMargin: '80px' }).observe(document.querySelector('.stages'));

  const hold = $('hold');
  const setOn = (v) => { on = v; hold.innerHTML = icon(v ? 'pause' : 'play'); hold.setAttribute('aria-label', v ? 'Pause the simulation' : 'Run the simulation'); if (v) go(); };
  hold.onclick = () => setOn(!on);
  if (still.matches) setOn(false);

  const slider = $('rate');
  const paint = () => { slider.style.setProperty('--at', `${(slider.value / slider.max) * 100}%`); $('rate-is').textContent = +slider.value ? `${slider.value} a second` : 'none'; slider.setAttribute('aria-valuetext', $('rate-is').textContent); };
  const apply = () => stages.forEach((s) => x.change(s.at, rate, patient));
  slider.oninput = () => { rate = +slider.value; paint(); apply(); };
  paint();
  choose(document.querySelector('.controls .seg'), (b) => { patient = +b.dataset.patient; apply(); });

  // Fifty crowds, each played out twice, as fast as this computer can. One column is one crowd.
  const plot = $('plot'), H = 320, TOP = 24, FLOOR = 292;
  const rows = [{ name: 'Without', colour: '#8e8e93', v: [] }, { name: 'With', colour: BLUE, v: [] }];
  const down = (s) => FLOOR - (Math.min(16, s) / 16) * (FLOOR - TOP);
  function drawPlot() {
    const W = Math.max(300, plot.clientWidth), L = 104, R = W - 40, col = (R - L) / 50, dot = Math.min(4.5, col * 0.42);
    const mids = rows.map((r) => middle(r.v.filter(Number.isFinite)));
    // Labels sit beside their own dots, and never on top of each other.
    let at = mids.map((m, i) => down(Number.isFinite(m) ? m : i ? 0.3 : 10));
    if (Math.abs(at[0] - at[1]) < 62) at = [Math.min(at[1], FLOOR) - 62, at[1]];
    const grid = [0, 5, 10, 15].map((t) => `<line x1="${L}" x2="${R}" y1="${down(t)}" y2="${down(t)}" stroke="#2c2c2e"/><text x="${W}" y="${down(t) + 5}" text-anchor="end">${t} s</text>`).join('');
    const marks = rows.map((r) => r.v.map((s, n) => {
      const x = (L + col * (n + 0.5)).toFixed(1);
      return Number.isFinite(s)
        ? `<circle cx="${x}" cy="${down(s).toFixed(1)}" r="${dot.toFixed(1)}" fill="${r.colour}"><title>Crowd ${n + 1}, ${r.name.toLowerCase()}: ${s.toFixed(2)} s</title></circle>`
        : `<circle cx="${x}" cy="${TOP - 8}" r="${(dot - 1).toFixed(1)}" fill="none" stroke="${r.colour}" stroke-width="1.5"><title>Crowd ${n + 1}, ${r.name.toLowerCase()}: no page opened</title></circle>`;
    }).join('')).join('');
    const names = rows.map((r, i) => `<text x="0" y="${at[i] - 14}">${r.name}</text><text class="val" x="0" y="${at[i] + 17}">${Number.isFinite(mids[i]) ? seconds(mids[i]) : r.v.length ? 'never' : '–'}</text>`).join('');
    const said = rows.map((r, i) => `${r.name}: ${Number.isFinite(mids[i]) ? seconds(mids[i]) : 'no page opened'}`).join('. ');
    plot.innerHTML = `<svg viewBox="0 0 ${W} ${H}" role="img" aria-label="A typical page in ${rows[0].v.length} crowds. ${said}">${grid}${marks}${names}</svg>`;
  }
  drawPlot();
  addEventListener('resize', drawPlot);
  const fifty = $('fifty');
  fifty.onclick = () => {
    fifty.disabled = true;
    rows.forEach((r) => { r.v = []; });
    const lab = x.create(1, 0, 0, 0), first = 1 + Math.floor(Math.random() * 1e6), r = rate, p = patient;
    let n = 0;
    const step = () => {
      const until = performance.now() + 24;
      while (n < 50 && performance.now() < until) {
        const t = read(lab, x.trial(lab, first + n++, 40, r, p)), half = t.length / 2;
        rows[0].v.push(t[0]); rows[1].v.push(t[half]);
      }
      drawPlot();
      fifty.textContent = n < 50 ? `Crowd ${n} of 50` : 'Send 50 more';
      if (n < 50) requestAnimationFrame(step); else { fifty.disabled = false; x.drop_stage(lab); }
    };
    step();
  };
  // The first fifty go by themselves once somebody is looking.
  new IntersectionObserver(([e], o) => { if (e.isIntersecting) { o.disconnect(); fifty.click(); } }, { threshold: 0.6 }).observe(plot);
}
live().catch((e) => { console.error(e); document.querySelector('.stages').insertAdjacentHTML('beforebegin', '<p class="lead">This browser could not start the simulation. The recordings above show the same thing.</p>'); });

/* The charts, from the raw results. */
{
  const ABOUT = {
    overload: 'Two workers, ten people, 20 crawler requests a second. One crawler in six waits when it is asked to.',
    flood: 'Two workers, ten people, 150 crawler requests a second. One crawler in six waits when it is asked to.',
    bigsite: 'Six workers, 24 people, 80 crawler requests a second, about seven times too much. One crawler in six waits.',
    'patient-overload': 'Two workers, ten people, 20 crawler requests a second. Every crawler waits its turn like a browser would.',
    'patient-flood': 'Two workers, ten people, 150 crawler requests a second. Every crawler waits its turn like a browser would.',
  };
  const METRICS = [
    { name: 'A typical page takes', of: (c) => (c.p50_ms === null ? NaN : c.p50_ms / 1000), say: (v) => (Number.isFinite(v) ? `${v.toFixed(1)} s` : 'nothing loaded'), top: () => 15 },
    { name: 'Pages people opened', of: (c) => c.pages, say: (v) => String(v), top: (v) => Math.max(...v) * 1.04 },
    { name: 'Pages people gave up on', of: (c) => c.gave_up_pct, say: (v) => `${Math.round(v)}%`, top: () => 100 },
  ];
  const kept = new Map();
  const results = (t) => { if (!kept.has(t)) kept.set(t, Promise.all([7, 11, 23].map((s) => fetch(`data/${t}-${s}.json`).then((r) => r.json())))); return kept.get(t); };
  async function draw(test) {
    const runs = await results(test);
    $('about').textContent = ABOUT[test];
    $('charts').innerHTML = METRICS.map((m) => {
      const sets = ['observe', 'protect'].map((mode) => runs.map((r) => m.of(r.phases.find((p) => p.mode === mode).client)));
      const top = m.top(sets.flat().filter(Number.isFinite));
      return `<div class="chart"><h3>${m.name}</h3>${sets.map((v, i) => {
        const mid = v.every(Number.isFinite) ? middle(v) : NaN, pc = (n) => `${Math.min(100, (n / top) * 100).toFixed(2)}%`;
        return `<div class="row${i ? ' with' : ''}"><p><span>${i ? 'With' : 'Without'}</span><b>${m.say(mid)}</b></p><div class="track" role="img" aria-label="Three runs: ${v.map(m.say).join(', ')}" title="Three runs: ${v.map(m.say).join(', ')}">${Number.isFinite(mid) ? `<i style="width:${pc(mid)}"></i>` : ''}${v.filter(Number.isFinite).map((n) => `<u style="left:${pc(n)}"></u>`).join('')}</div></div>`;
      }).join('')}</div>`;
    }).join('');
    $('files').innerHTML = `Raw files: ${[7, 11, 23].map((s) => `<a href="${REPO}/blob/main/docs/benchmarks/${test}-${s}.json">${test}-${s}.json</a>`).join(', ')}<a class="ref" href="#s5" aria-label="Note 5">5</a>`;
  }
  choose($('tests'), (b) => draw(b.dataset.test));
  draw('overload').catch(() => {});
}
