/** Wicketgate around a plain `node:http` request listener. */

import type { IncomingMessage, ServerResponse } from 'node:http';
import { wicketgate } from './index.js';
import type { WicketMiddleware, WicketOptions } from './index.js';

export type HttpHandler = (req: IncomingMessage, res: ServerResponse) => void;
export type GuardedHandler = HttpHandler & Pick<WicketMiddleware, 'stats' | 'setMode'>;

/** `createServer(guard((req, res) => ..., options))` */
export function guard(handler: HttpHandler, options: WicketOptions = {}): GuardedHandler {
  const gate = wicketgate(options);
  return Object.assign((req: IncomingMessage, res: ServerResponse) => gate(req, res, () => handler(req, res)), {
    stats: gate.stats,
    setMode: gate.setMode,
  });
}

export default guard;
export type { Stats, WicketOptions } from './index.js';
