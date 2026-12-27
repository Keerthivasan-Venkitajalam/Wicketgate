// When each thing happens, in seconds. The 3D shots and their lengths are in site/tickets/film.mjs.
import { SHOTS } from '../../site/tickets/film.mjs';
export const FPS = 30;
export const RACE = 14.0, HONEST = 9.0;
const order = [['line', SHOTS.line.seconds], ['address', SHOTS.address.seconds], ['gate', SHOTS.gate.seconds], ['cost', SHOTS.cost.seconds], ['turns', SHOTS.turns.seconds], ['race', RACE], ['honest', HONEST], ['ending', SHOTS.ending.seconds]];
let at = 0;
/** Where every scene starts, and when the film ends. */
export const START = Object.fromEntries(order.map(([name, seconds]) => { const here = [name, +at.toFixed(3)]; at += seconds; return here; }));
export const END = +at.toFixed(3);
/** The recording starts a little after its scene and runs three times as fast as it did. */
export const RUN = { from: 1.1, speed: 3 };
