// The film, shot by shot. Every shot is a function of its own seconds.
import { PROMO, ROAD } from './shots.mjs';

export const FPS = 30;
const mix = (a, b, k) => (Array.isArray(a) ? a.map((v, i) => v + (b[i] - v) * k) : a + (b - a) * k);
const clamp = (k) => Math.min(1, Math.max(0, k)), ease = (k) => { const c = clamp(k); return c * c * c * (c * (c * 6 - 15) + 10); }, out = (k) => 1 - (1 - clamp(k)) ** 3;
const base = { width: 1080, height: 1350, samples: 144, shadow: 2048, edge: 3.5, key: [-2, 5, 8] };
/** Only the tickets near the camera are laid out, however far the line has moved. */
const line = ({ head, first = 1, count = 20, ...rest }) => { const gone = Math.max(0, Math.floor(-head) - 5); return { ...rest, head: head + gone, first: first + gone, count }; };

const A = -0.5, along = [Math.cos(A), -Math.sin(A)], beside = [Math.sin(A), Math.cos(A)];
const straight = { swing: 0, wave: 1, phase: 0, drift: A, from: -14, to: 14 };
const TURN = Math.atan2(along[0], along[1]);

const STACKS = [
  { name: 'home', says: '25 ms', sheets: 5, at: [-1.62, 1.35], turn: 0.1, start: 0.25, takes: 0.4 },
  { name: 'a project', says: '60 ms', sheets: 12, at: [0.02, 1.72], turn: -0.05, start: 0.45, takes: 0.6 },
  { name: 'a commit', says: '350 ms', sheets: 70, at: [1.6, 1.2], turn: -0.13, start: 0.6, takes: 1.3 },
  { name: 'blame', says: '500 ms', sheets: 100, at: [-0.92, -0.55], turn: 0.07, start: 0.8, takes: 1.6 },
  { name: 'an archive', says: '1.5 s', sheets: 300, at: [0.78, -0.85], turn: -0.08, start: 0.7, takes: 2.0 },
];

export const SHOTS = {
  /** Close to the person at the front, then back, while the line scrolls past as it does on the website. */
  line: {
    seconds: 10.6,
    at: (t) => {
      const k = ease((t - 3.4) / 3.2), go = Math.max(0, t - 4.2);
      return { ...base, lines: [line({ road: ROAD, head: -0.4 - 0.022 * t - 1.02 * go * go / (go + 1.4) })],
        eye: mix([0.06, 0.9, 3.15 - 0.05 * t], [0.45, 2.0, 5.7], k), look: mix([0.2, 0.8, 0], [1.05, 0.9, 0], k), fov: mix(34, 38, k), focus: mix(3.0, 5.6, k), lens: mix(0.075, 0.03, k) };
    },
  },
  /** The same line, close by, with an address on every ticket. It speeds up, then comes to rest. */
  address: {
    seconds: 7.8,
    at: (t) => ({ ...base, lines: [line({ road: { ...ROAD, swing: 0.62, wave: 7.5, phase: -0.6, drift: 0.3 }, kind: 'address', head: -1.2 - 17 * ease(t / 7.0) - 0.05 * t, count: 18 })],
      eye: [0.12 - 0.05 * t, 1.2, 3.75], look: [0.66, 0.98, 0], fov: 38, focus: 3.7, lens: 0.05 }),
  },
  /** The gate, on its own. It is also the logo. */
  gate: {
    seconds: 3.0,
    at: (t) => ({ ...base, gate: { at: [0, 0], turn: 0, open: 1.15 * ease((t - 0.7) / 1.7) }, eye: [mix(-0.9, 0.35, ease(t / 3.2)), 2.15, 12.4 - 0.35 * t], look: [0, 2.72, 0], lit: [0, 1.6, 0], fov: 31 }),
  },
  /** What each page costs, in paper. One sheet is five milliseconds. */
  cost: {
    seconds: 3.8,
    at: (t) => ({ ...base, t, stacks: STACKS, eye: [mix(-0.8, 0.5, ease(t / 5)), 7.3, 8.1], look: [0.02, 1.66, 0], lit: [0, 0.6, 0], fov: 38, key: [-4, 5, 6] }),
  },
  /** The line waits. People who are already reading walk in. */
  turns: {
    seconds: 7.0,
    at: (t) => {
      const walk = (from, kind, first, start) => ({ road: straight, kind, first, count: 1, lean: 0.03, head: start - (kind === 'blue' ? 3.7 : 2.6) * Math.max(0, t - from) });
      const singles = [walk(0.9, 'white', 4, 1.0), walk(3.0, 'blue', 1, 7.6), walk(4.3, 'blue', 2, 7.6), walk(5.6, 'blue', 3, 7.6)].filter((p) => p.head < 7.5 && p.head > -6);
      const near = Math.max(0, ...singles.map((p) => clamp(1 - (Math.abs(p.head + 0.3) - 1.0) / 1.2))) * clamp((t - 0.3) / 0.5);
      return { ...base, key: [3, 6, 6], gate: { at: [0, 0], turn: TURN, open: 1.5 * ease(near) },
        lines: [{ road: { swing: 0.7, wave: 10, phase: -Math.PI / 2, drift: A + 0.7, from: -4, to: 30, at: [-beside[0] * 1.45 + along[0] * 0.7, -beside[1] * 1.45 + along[1] * 0.7] }, kind: 'queue', first: 5, count: 16, lean: 0.05, head: 0.25 + 0.95 * (1 - ease((t - 1.5) / 1.3)) }, ...singles],
        eye: [mix(4.3, 3.7, ease(t / 7)), 2.9, 10.6], look: [1.18, 2.36, 0], lit: [1.2, 1, 0], fov: 37.5 };
    },
  },
  /** Somebody comes round the corner and to the front. Then back, to the whole line. */
  ending: {
    seconds: 12.0, still: 8.6,
    at: (t) => {
      const k = ease((t - 4.0) / 3.6);
      return { ...base, lines: [{ road: PROMO.road, head: -0.5 + 4.6 * (1 - out(t / 3.7)) , first: 1, count: 24 }],
        eye: mix([-0.45, 1.15, 3.5], [-0.02, 2.35, 5.45], k), look: mix([-0.05, 0.95, 0], [0.62, 1.36, 0], k), fov: 36, focus: mix(3.35, 5.0, k), lens: mix(0.075, 0.02, k) };
    },
  },
};
