/** Wicketgate for Fastify. `await app.register(fastifyWicketgate, options)`, before your routes. */

import type { IncomingMessage, ServerResponse } from 'node:http';
import { wicketgate } from './index.js';
import type { WicketOptions } from './index.js';

/** The parts of Fastify this needs, so that Fastify does not have to be a dependency. */
interface RequestLike {
  raw: IncomingMessage;
}
interface ReplyLike {
  raw: ServerResponse;
  hijack(): unknown;
}
type Done = (err?: Error) => void;
interface InstanceLike {
  addHook(name: 'onRequest', hook: (request: RequestLike, reply: ReplyLike, done: Done) => void): unknown;
  decorate(name: string, value: unknown): unknown;
}

export type FastifyWicketgate = (fastify: InstanceLike, options: WicketOptions, done: Done) => void;

/** Runs before routing. `app.wicketgate.stats()` tells what the gate has seen. */
export const fastifyWicketgate: FastifyWicketgate = (fastify, options, done) => {
  const gate = wicketgate(options);
  fastify.addHook('onRequest', (request, reply, go) => {
    gate(request.raw, reply.raw, () => go());
    // Answered by the gate, so Fastify has nothing left to do.
    if (reply.raw.writableEnded) reply.hijack();
  });
  fastify.decorate('wicketgate', gate);
  done();
};

// What `fastify-plugin` does: the hook is for the whole app, not only for this plugin.
Object.assign(fastifyWicketgate, { [Symbol.for('skip-override')]: true });

export default fastifyWicketgate;
export type { Stats, WicketOptions } from './index.js';
