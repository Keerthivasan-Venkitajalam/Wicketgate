/**
 * Raw `node:http` adapter for {@link wicketgate}.
 *
 * `guard(handler, options)` wraps a plain `(req, res)` request listener with the
 * gate. The core already speaks the `node:http` request/response surface, so the
 * returned listener applies the gate and, when the request is admitted, calls
 * your original handler; when the gate closes the door it has already written the
 * `503` + `Retry-After` + waiting page to `res`.
 *
 * ```ts
 * import { createServer } from 'node:http';
 * import { guard } from '@wicketgate/node/http';
 *
 * const app = guard(
 *   (req, res) => {
 *     res.setHeader('Content-Type', 'text/plain');
 *     res.end('hello');
 *   },
 *   { mode: 'protect', capacity: 8, secret: process.env.WICKET_SECRET },
 * );
 *
 * createServer(app).listen(3000);
 * // app.stats() -> a live snapshot of what the gate has seen
 * ```
 *
 * Zero dependencies; nothing but `node:http` types.
 */

import { wicketgate } from './index.js';
import type {
  WicketOptions,
  WicketRequest,
  WicketResponse,
  WicketMiddleware,
  NextFunction,
} from './index.js';
import type { IncomingMessage, ServerResponse } from 'node:http';

/** A plain `node:http` request listener. */
export type HttpHandler = (req: IncomingMessage, res: ServerResponse) => void;

/** The guarded listener, with the core's inspection helpers attached. */
export type GuardedHandler = HttpHandler & {
  stats: WicketMiddleware['stats'];
  reset: WicketMiddleware['reset'];
};

export function guard(handler: HttpHandler, options: WicketOptions = {}): GuardedHandler {
  const gate: WicketMiddleware = wicketgate(options);

  const guarded = function guarded(req: IncomingMessage, res: ServerResponse): void {
    const next: NextFunction = (err?: unknown) => {
      if (err) {
        if (!res.headersSent) {
          res.statusCode = 500;
          res.setHeader('Content-Type', 'text/plain; charset=utf-8');
        }
        res.end('Internal Server Error');
        return;
      }
      // Admitted: run the wrapped handler against the real request/response.
      handler(req, res);
    };

    // `IncomingMessage` and `ServerResponse` already satisfy the core's minimal
    // request/response shapes; the gate writes any 503 straight to `res`.
    gate(req as unknown as WicketRequest, res as unknown as WicketResponse, next);
  } as GuardedHandler;

  guarded.stats = () => gate.stats();
  guarded.reset = () => gate.reset();
  return guarded;
}

export default guard;
export type { WicketOptions, WicketStats, WicketMiddleware } from './index.js';
