export const FRAMES = 48;
export const ROAD = { swing: 1.0, wave: 5.4, phase: -0.95, drift: 0.44, from: -9, to: 30 };
const HERO = { width: 1920, height: 860, samples: 240, road: ROAD, first: 1, count: 26, eye: [0.62, 1.8, 5.15], look: [1.62, 0.36, 0], fov: 30, key: [-2, 5, 8] };
/** The queue moves up as the page is scrolled. */
export const hero = (t) => ({ ...HERO, head: -0.42 - t * 3.3 });
export const PROMO = { width: 2400, height: 2400, samples: 240, road: { swing: 1.08, wave: 5.6, phase: -0.8, drift: 0.8, from: -9, to: 30 }, first: 1, count: 26, head: -0.52, eye: [-0.12, 2.35, 4.75], look: [0.72, 1.08, 0], fov: 37.5, key: [-2, 5, 8] };

const mix = (a, b, k) => a.map((v, i) => v + (b[i] - v) * k), ease = (k) => k * k * (3 - 2 * k);
// The first cut of the film. The film as it is now is in film.mjs.
/** 0 to 1: close to the person at the front, then up and back along the line. */
export const OPENING = (t) => {
  const k = ease(Math.min(1, Math.max(0, (t - 0.3) / 0.7)));
  return { width: 1080, height: 1350, samples: 128, road: ROAD, first: 1, count: 26, head: -0.42 - 0.12 * t, eye: mix([0.02, 0.92, 3.3], [-0.2, 3.7, 7.4], k), look: mix([0.18, 0.78, 0], [1.42, 0.95, -2.2], k), fov: 34, key: [-2, 5, 8] };
};
/** 0 to 1: the line moves up behind the last words. */
export const ENDING = (t) => ({ ...PROMO, width: 1080, height: 1350, samples: 128, head: -0.3 - 0.3 * t, eye: [0.05, 2.3, 5.3], look: [0.62, 1.32, 0], fov: 36 });
