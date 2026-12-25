/**
 * Koa adapter for {@link wicketgate}.
 *
 * Returns Koa middleware (`async (ctx, next)`) that wraps the framework-agnostic
 * core. When the core admits the request, it awaits `next()` so the rest of your
 * Koa stack runs; when the core gates a brand-new stranger under load, it sets
 * `ctx.status = 503`, the `Retry-After` header and the no-JavaScript waiting page
 * as the body, and does not call `next()`.
 *
 * ```ts
 * import Koa from 'koa';
 * import { koaWicketgate } from '@wicketgate/node/koa';
 *
 * const app = new Koa();
 * const gate = koaWicketgate({
 *   mode: 'protect',
 *   capacity: 8,
 *   secret: process.env.WICKET_SECRET,
 * });
 * app.use(gate);
 * // gate.stats() -> a live snapshot of what the gate has seen
 * ```
 *
 * It adds **no runtime dependency on Koa** — `ctx` is duck-typed to just the
 * surface this adapter touches, so the package builds and installs with zero
 * dependencies. (Koa is a peer you already have.)
 */

import { wicketgate } from './index.js';
import type { WicketOptions, WicketRequest, WicketMiddleware } from './index.js';
import { runGate } from './shared.js';

/** The bits of a Koa `ctx` this adapter touches. Koa's context satisfies it. */
export interface KoaContextLike {
  req: {
    url?: string | undefined;
    method?: string | undefined;
    headers: Record<string, string | string[] | undefined>;
  };
  res: { on(event: string, listener: (...args: unknown[]) => void): unknown };
  status: number;
  body: unknown;
  set(field: string, value: string | string[]): unknown;
}

export type KoaNext = () => Promise<unknown>;

/** Koa middleware with the core's inspection helpers attached. */
export type KoaWicketgateMiddleware = ((
  ctx: KoaContextLike,
  next: KoaNext,
) => Promise<void>) & {
  stats: WicketMiddleware['stats'];
  reset: WicketMiddleware['reset'];
};

export function koaWicketgate(options: WicketOptions = {}): KoaWicketgateMiddleware {
  const gate: WicketMiddleware = wicketgate(options);

  const middleware = async function wicketgateKoa(
    ctx: KoaContextLike,
    next: KoaNext,
  ): Promise<void> {
    const req: WicketRequest = {
      url: ctx.req.url,
      method: ctx.req.method,
      headers: ctx.req.headers,
    };

    const outcome = runGate(gate, req, ctx.res);
    if (outcome === null) {
      // Admitted: run the rest of the Koa stack.
      await next();
      return;
    }

    // Gated: hand Koa the core's 503. Set the status (explicitly, so Koa does
    // not reset it) and headers before the body, so our `Content-Type` stands.
    ctx.status = outcome.statusCode;
    for (const [name, value] of Object.entries(outcome.headers)) {
      ctx.set(name, Array.isArray(value) ? value.map(String) : String(value));
    }
    ctx.body = outcome.body;
  } as KoaWicketgateMiddleware;

  middleware.stats = () => gate.stats();
  middleware.reset = () => gate.reset();
  return middleware;
}

export default koaWicketgate;
export type { WicketOptions, WicketStats, WicketMiddleware } from './index.js';
