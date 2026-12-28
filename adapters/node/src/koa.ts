/** Wicketgate for Koa. `app.use(koaWicketgate(options))`, before everything else. */

import type { IncomingMessage, ServerResponse } from 'node:http';
import { wicketgate } from './index.js';
import type { WicketMiddleware, WicketOptions } from './index.js';

/** The part of a Koa context this needs, so that Koa does not have to be a dependency. */
export interface KoaContextLike {
  req: IncomingMessage;
  res: ServerResponse;
  respond?: boolean;
}

export type KoaWicketgate = ((ctx: KoaContextLike, next: () => Promise<unknown>) => Promise<void>) &
  Pick<WicketMiddleware, 'stats' | 'setMode'>;

export function koaWicketgate(options: WicketOptions = {}): KoaWicketgate {
  const gate = wicketgate(options);
  const middleware = async (ctx: KoaContextLike, next: () => Promise<unknown>): Promise<void> => {
    const goes = await new Promise<boolean>((resolve) => {
      // The gate has answered, or the visitor has left the line.
      ctx.res.once('close', () => resolve(false));
      gate(ctx.req, ctx.res, () => resolve(true));
      if (ctx.res.writableEnded) resolve(false);
    });
    if (goes) await next();
    else ctx.respond = false;
  };
  return Object.assign(middleware, { stats: gate.stats, setMode: gate.setMode });
}

export default koaWicketgate;
export type { Stats, WicketOptions } from './index.js';
