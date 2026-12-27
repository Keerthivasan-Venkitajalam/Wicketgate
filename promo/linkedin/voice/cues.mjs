// Which part of the reading goes where: seconds in take-1.mp3, and the moment in the film.
import { START as S } from '../beats.mjs';
export const FILE = 'take-1.mp3';
export const CUES = [
  { from: 0.00, to: 2.19, at: 0.7, says: 'This is the line for a small website.' },
  { from: 2.46, to: 3.12, at: 4.9, says: 'One person.' },
  { from: 3.67, to: 7.12, at: 6.25, says: 'Everybody else is a crawler, pretending to be Chrome.' },
  { from: 7.49, to: 11.09, at: S.address + 0.5, says: 'They come from home connections, with a new address every time.' },
  { from: 11.53, to: 13.48, at: S.address + 4.9, says: 'So blocking addresses does nothing.' },
  { from: 13.96, to: 15.68, at: S.gate + 0.6, says: 'Wicketgate stands in front.' },
  { from: 16.02, to: 19.90, at: S.cost + 1.55, says: 'It learns which pages are expensive, and makes those take turns.' },
  { from: 20.17, to: 22.72, at: S.turns + 3.0, says: 'People who are already reading go first.' },
  { from: 23.21, to: 26.45, at: S.race + 0.5, says: 'Here’s the same site twice, under the same crawlers.' },
  { from: 26.84, to: 28.56, at: S.race + 5.3, says: 'Without it, you mostly wait.' },
  { from: 28.92, to: 30.62, at: S.race + 8.4, says: 'With it, you mostly read.' },
  { from: 31.11, to: 33.94, at: S.honest + 0.4, says: 'These are simulated crowds, on one laptop.' },
  { from: 34.52, to: 38.87, at: S.honest + 3.6, says: 'The slowest pages barely improve, and crawlers that wait still get in.' },
  { from: 39.31, to: 40.92, at: S.ending + 1.7, says: 'But people can keep reading.' },
  { from: 41.41, to: 44.10, at: S.ending + 4.9, says: 'Wicketgate. Crawlers can take a number.' },
];
