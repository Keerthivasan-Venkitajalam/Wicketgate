// The sound, made from nothing but arithmetic: paper, a door, and one note for every page somebody opened.
// Writes sound.wav. Every tick is taken from the picture: a ticket passing, a sheet landing, a page in the recording.
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { END, RUN, START as S } from './beats.mjs';
import { SHOTS } from '../../site/tickets/film.mjs';

const here = dirname(fileURLToPath(import.meta.url)), RATE = 48000, N = Math.round(END * RATE);
const dry = [new Float32Array(N), new Float32Array(N)], wet = [new Float32Array(N), new Float32Array(N)];
let seed = 7;
const noise = () => { seed = (seed * 16807) % 2147483647; return (seed / 1073741824) - 1; };
/** Adds a sound at a moment. `pan` runs from -1 to 1, `room` says how much of it echoes. */
function put(at, seconds, volume, make, { pan = 0, room = 0.2 } = {}) {
  const from = Math.round(at * RATE), n = Math.round(seconds * RATE), l = Math.cos((pan + 1) * Math.PI / 4), r = Math.sin((pan + 1) * Math.PI / 4);
  for (let i = 0; i < n; i++) {
    const k = from + i;
    if (k < 0 || k >= N) continue;
    const v = make(i / RATE) * volume;
    dry[0][k] += v * l; dry[1][k] += v * r; wet[0][k] += v * l * room; wet[1][k] += v * r * room;
  }
}
/** Paper: a very short burst of filtered noise with a small body under it. */
function paper(at, volume = 1, { pan = 0, bright = 0.5, body = 170 } = {}) {
  let a = 0, b = 0;
  put(at, 0.09, 0.2 * volume, (t) => { const w = noise(); a += (w - a) * (0.25 + 0.5 * bright); b += (a - b) * 0.12; return (a - b) * Math.exp(-t * 95) + 0.55 * Math.sin(2 * Math.PI * body * t) * Math.exp(-t * 60); }, { pan, room: 0.12 });
}
/** A soft struck note. */
const note = (at, hz, volume, { pan = 0, long = 1.6, room = 0.5 } = {}) => put(at, long * 2.2, 0.16 * volume, (t) => {
  const on = Math.min(1, t / 0.004);
  return on * (Math.sin(2 * Math.PI * hz * t) * Math.exp(-t * 3 / long) + 0.28 * Math.sin(4.003 * Math.PI * hz * t) * Math.exp(-t * 6 / long) + 0.1 * Math.sin(8.01 * Math.PI * hz * t) * Math.exp(-t * 14 / long));
}, { pan, room });
const thud = (at, volume, hz = 74) => put(at, 0.5, 0.42 * volume, (t) => Math.sin(2 * Math.PI * (hz + 40 * Math.exp(-t * 45)) * t) * Math.exp(-t * 13) * Math.min(1, t / 0.002), { room: 0.35 });
const midi = (n) => 440 * 2 ** ((n - 69) / 12);

// Tickets that pass the front of the picture.
for (const name of ['line', 'address', 'ending']) {
  const { seconds, still = seconds, at } = SHOTS[name], where = (t) => { const l = at(t).lines[0]; return l.head - (l.first - 1); };
  let before = Math.floor(where(0));
  for (let t = 0; t < Math.min(seconds, still); t += 0.004) {
    const now = Math.floor(where(t));
    if (now !== before) { const speed = Math.abs(where(t + 0.05) - where(t)) / 0.05; paper(S[name] + t, Math.min(1, 0.45 + speed * 0.12), { pan: -0.25, bright: 0.35 + Math.min(0.5, speed * 0.1), body: 150 + (Math.abs(now) % 3) * 14 }); before = now; }
  }
}
// The door: a latch, then a soft stop.
const latch = (at, v = 1) => { paper(at, 0.9 * v, { bright: 0.9, body: 900 }); paper(at + 0.045, 0.6 * v, { bright: 0.8, body: 620 }); };
latch(S.gate + 0.85); thud(S.gate + 2.25, 0.5);
note(S.gate + 0.1, midi(50), 1.0, { long: 3 }); note(S.gate + 0.1, midi(57), 0.7, { long: 3 });
{
  let open = false;
  for (let t = 0; t < SHOTS.turns.seconds; t += 0.004) {
    const now = SHOTS.turns.at(t).gate.open > 0.12;
    if (now !== open) { if (now) latch(S.turns + t, 0.8); else thud(S.turns + t, 0.55, 82); open = now; }
  }
  for (const [i, from] of [3.0, 4.3, 5.6].entries()) note(S.turns + from + 1.0, midi([74, 78, 81][i]), 0.55, { pan: 0.5 - i * 0.2, long: 1.4 });
}
// Sheets landing. Every one is there, up to one in eight milliseconds.
for (const s of SHOTS.cost.at(0).stacks) {
  let last = -1;
  for (let i = 0; i < s.sheets; i++) { const at = s.start + (i / s.sheets) * s.takes + 0.26; if (at - last > 0.008) { paper(S.cost + at, 0.2 + 0.25 / Math.sqrt(s.sheets), { pan: s.at[0] / 2.4, bright: 0.6 + 0.3 * Math.abs(noise()), body: 210 - s.sheets * 0.25 }); last = at; } }
  thud(S.cost + s.start + s.takes + 0.26, 0.2 + s.sheets / 420, 110 - s.sheets * 0.13);
}
// The recording: a low note for every page without the gate, the next one up for every page with it.
const take = JSON.parse(readFileSync(join(here, 'recording/take.json'), 'utf8')), scale = [0, 2, 4, 7, 9];
take.sides.forEach(({ log }, side) => log.filter((v) => v.opened && v.opened <= take.seconds * 1000).forEach((v, n) => {
  const at = S.race + RUN.from + v.opened / 1000 / RUN.speed;
  if (side) note(at, midi(62 + 12 * Math.floor(n / 5) + scale[n % 5]), 0.62 - n * 0.012, { pan: 0.35, long: 1.2 }); else { note(at, midi(38), 1.3, { pan: -0.35, long: 2.4 }); thud(at, 0.3); }
}));
for (const [i, d] of [0.25, 3.55, 5.85].entries()) note(S.honest + d, midi([45, 43, 40][i]), 1.1, { long: 3.2, room: 0.7 });
for (const [i, n] of [50, 57, 62, 66, 69, 74].entries()) note(S.ending + 5.9 + i * 0.07, midi(n), 0.75 - i * 0.06, { long: 5, pan: (i - 2.5) * 0.12, room: 0.7 });

// A quiet chord under everything, breathing slowly. It thins out for the honest part.
const chords = [[0, [38, 50, 57, 64]], [S.address, [35, 47, 54, 62]], [S.gate, [43, 50, 57, 62]], [S.turns, [38, 50, 57, 66]], [S.race, [43, 50, 59, 62]], [S.honest, [33, 45]], [S.ending, [43, 50, 57, 62]], [S.ending + 5.9, [38, 50, 57, 62, 66]], [END + 1, []]];
chords.slice(0, -1).forEach(([from, notes], c) => {
  const to = chords[c + 1][0], long = to - from + 1.6;
  notes.forEach((n, i) => { const hz = midi(n), drift = 0.11 + i * 0.037; put(from - 0.4, long, 0.017 * (n < 45 ? 1.5 : 1), (t) => Math.min(1, t / 1.4, (long - t) / 1.4) * (0.75 + 0.25 * Math.sin(2 * Math.PI * drift * t + i)) * (Math.sin(2 * Math.PI * hz * t) + 0.5 * Math.sin(2 * Math.PI * hz * 1.003 * t) + 0.18 * Math.sin(4 * Math.PI * hz * t)), { pan: (i - 1.5) * 0.3, room: 0.3 }); });
});

// The room: four echoes that feed themselves, on either side, then two that blur them.
const echo = (x, times, blur) => {
  const y = new Float32Array(N);
  for (const [ms, g] of times) { const d = Math.round(ms * RATE / 1000), b = new Float32Array(d); let p = 0, low = 0; for (let i = 0; i < N; i++) { const o = b[p]; low += (o - low) * 0.45; b[p] = x[i] + low * g; y[i] += o * 0.25; p = (p + 1) % d; } }
  for (const ms of blur) { const d = Math.round(ms * RATE / 1000), b = new Float32Array(d); let p = 0; for (let i = 0; i < N; i++) { const o = b[p], v = y[i] + o * 0.6; b[p] = v; y[i] = o - 0.6 * v; p = (p + 1) % d; } }
  return y;
};
const room = [echo(wet[0], [[41.3, 0.8], [47.9, 0.79], [53.7, 0.77], [61.1, 0.75]], [5.1, 1.7]), echo(wet[1], [[42.7, 0.8], [49.3, 0.79], [55.1, 0.77], [59.9, 0.75]], [5.3, 1.9])];
const mix = [0, 1].map((c) => dry[c].map((v, i) => v + room[c][i] * 0.9));
let peak = 0; for (const c of mix) for (const v of c) peak = Math.max(peak, Math.abs(v));
const gain = 0.5 / peak, fade = (i) => Math.min(1, i / (0.05 * RATE), (N - i) / (1.6 * RATE)), wav = Buffer.alloc(44 + N * 4);
wav.write('RIFF', 0); wav.writeUInt32LE(36 + N * 4, 4); wav.write('WAVEfmt ', 8); wav.writeUInt32LE(16, 16); wav.writeUInt16LE(1, 20); wav.writeUInt16LE(2, 22); wav.writeUInt32LE(RATE, 24); wav.writeUInt32LE(RATE * 4, 28); wav.writeUInt16LE(4, 32); wav.writeUInt16LE(16, 34); wav.write('data', 36); wav.writeUInt32LE(N * 4, 40);
for (let i = 0; i < N; i++) for (const c of [0, 1]) wav.writeInt16LE(Math.round(Math.max(-1, Math.min(1, mix[c][i] * gain * fade(i))) * 32767), 44 + i * 4 + c * 2);
writeFileSync(join(here, 'sound.wav'), wav);
console.log('sound', END, 's, peak before', peak.toFixed(2));
