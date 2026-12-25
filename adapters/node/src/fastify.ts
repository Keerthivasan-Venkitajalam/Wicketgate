/**
 * Fastify adapter for {@link wicketgate}.
 *
 * A Fastify plugin that wraps the framework-agnostic core and enforces the gate
 * in an `onRequest` hook — the earliest point in Fastify's lifecycle, before
 * routing and body parsing. When the core decides to gate a brand-new stranger
 * under load it replies `503` + `Retry-After` + the no-JavaScript waiting page;
 * otherwise the request continues to your route as usual.
 *
 * ```ts
 * import Fastify from 'fastify';
 * import { fastifyWicketgate } from '@wicketgate/node/fastify';
 *
 * const app = Fastify();
 * await app.register(fastifyWicketgate, {
 *   mode: 'protect',
 *   capacity: 8,
 *   secret: process.env.WICKET_SECRET,
 * });
 * app.get('/', async () => 'hello');
 * // app.wicketgate.stats() -> a live snapshot of what the gate has seen
 * ```
 *
 * It adds **no runtime dependency on Fastify** — the instance, request and reply
 * are duck-typed to just the surface this adapter touches, so the package builds
 * and installs with zero dependencies. (Fastify is a peer you already have.)
 */

import { wicketgate } from './index.js';
import type { WicketOptions, WicketRequest, WicketMiddleware } from './index.js';
import { runGate } from './shared.js';

type DoneFn = (err?: unknown) => void;

/** The bits of `request` this adapter reads. Fastify's request satisfies it. */
interface FastifyRequestLike {
  raw: {
    url?: string | undefined;
    method?: string | undefined;
    headers: Record<string, string | string[] | undefined>;
  };
}

/** The bits of `reply` this adapter uses. Fastify's reply satisfies it. */
interface FastifyReplyLike {
  raw: { on(event: string, listener: (...args: unknown[]) => void): unknown };
  code(statusCode: number): FastifyReplyLike;
  header(name: string, value: string | number | readonly string[]): FastifyReplyLike;
  send(payload: unknown): FastifyReplyLike;
}

/** The bits of the Fastify instance this plugin uses. */
interface FastifyInstanceLike {
  addHook(
    name: 'onRequest',
    handler: (request: FastifyRequestLike, reply: FastifyReplyLike, done: DoneFn) => void,
  ): unknown;
  hasDecorator?(name: string): boolean;
  decorate?(name: string, value: unknown): unknown;
}

/** Signature of the exported Fastify plugin. */
export type FastifyWicketgate = (
  fastify: FastifyInstanceLike,
  opts: WicketOptions,
  done: DoneFn,
) => void;

// `fastify-plugin` breaks a plugin out of Fastify's per-register encapsulation
// by tagging the function with this symbol, so its hooks apply to the whole app
// instead of only the child scope. We set the same flag ourselves rather than
// take a dependency on `fastify-plugin`.
const SKIP_OVERRIDE = Symbol.for('skip-override');

export const fastifyWicketgate: FastifyWicketgate = function fastifyWicketgate(
  fastify,
  opts,
  done,
) {
  const gate: WicketMiddleware = wicketgate(opts ?? {});

  fastify.addHook('onRequest', (request, reply, hookDone) => {
    const req: WicketRequest = {
      url: request.raw.url,
      method: request.raw.method,
      headers: request.raw.headers,
    };

    const outcome = runGate(gate, req, reply.raw);
    if (outcome === null) {
      // Admitted: continue the Fastify lifecycle to the route handler.
      hookDone();
      return;
    }

    // Gated: replay the core's 503 through Fastify's reply. Sending here (and
    // not calling hookDone) short-circuits the rest of the lifecycle.
    let r = reply.code(outcome.statusCode);
    for (const [name, value] of Object.entries(outcome.headers)) {
      r = r.header(name, value);
    }
    r.send(outcome.body);
  });

  // Expose the gate for inspection: `app.wicketgate.stats()` / `.reset()`.
  if (fastify.decorate && !(fastify.hasDecorator && fastify.hasDecorator('wicketgate'))) {
    fastify.decorate('wicketgate', gate);
  }

  done();
};

(fastifyWicketgate as unknown as Record<symbol, unknown>)[SKIP_OVERRIDE] = true;

export default fastifyWicketgate;
export type { WicketOptions, WicketStats, WicketMiddleware } from './index.js';
