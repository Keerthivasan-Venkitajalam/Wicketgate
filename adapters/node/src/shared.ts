/**
 * Internal glue shared by the framework adapters (Fastify, Koa).
 *
 * The core {@link wicketgate} factory bundles the *decision* and its *effect*
 * into one `(req, res, next)` call: when it admits a request it registers
 * `finish`/`close` listeners on `res` (to keep the in-flight count honest) and
 * calls `next()`; when it closes the door it writes a `503` straight to `res`.
 *
 * Fastify and Koa do not want us writing to their raw socket — they have their
 * own reply objects. So for those adapters we hand the core a tiny *capturing*
 * response: lifecycle listeners are forwarded to the real stream so the
 * in-flight count still drains, while the gate's status/headers/body writes are
 * captured for the adapter to replay through the framework's own API.
 *
 * This module is not part of the package's public surface; the adapters import
 * it relatively.
 */

import type {
  WicketRequest,
  WicketResponse,
  NextFunction,
  WicketMiddleware,
} from './index.js';

/** The slice of a Node response we forward lifecycle events to. */
export interface LifecycleTarget {
  on(event: string, listener: (...args: unknown[]) => void): unknown;
}

/** What the gate wrote when it decided to send the waiting page. */
export interface GateOutcome {
  statusCode: number;
  headers: Record<string, string | number | readonly string[]>;
  body: string;
}

/**
 * Run the core gate once for an adapter that cannot give the core its real
 * response object.
 *
 * Returns `null` when the request was admitted (the adapter should continue to
 * the handler), or a {@link GateOutcome} describing the `503` the gate produced.
 */
export function runGate(
  gate: WicketMiddleware,
  req: WicketRequest,
  lifecycle: LifecycleTarget,
): GateOutcome | null {
  const outcome: GateOutcome = { statusCode: 200, headers: {}, body: '' };
  let admitted = false;

  const res: WicketResponse = {
    get statusCode(): number {
      return outcome.statusCode;
    },
    set statusCode(value: number) {
      outcome.statusCode = value;
    },
    headersSent: false,
    setHeader(name: string, value: string | number | readonly string[]): void {
      outcome.headers[name] = value;
    },
    getHeader(name: string): unknown {
      return outcome.headers[name];
    },
    end(chunk?: unknown): void {
      if (chunk != null) outcome.body += String(chunk);
    },
    on(event: string, listener: (...args: unknown[]) => void): unknown {
      // Only the admit path registers these, and only for `finish`/`close`:
      // forward them so the real response draining decrements `inflight`.
      return lifecycle.on(event, listener);
    },
  };

  const next: NextFunction = () => {
    admitted = true;
  };

  gate(req, res, next);
  return admitted ? null : outcome;
}
