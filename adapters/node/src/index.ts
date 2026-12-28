/**
 * Wicketgate inside a Node app. The decisions are made by `wicketgate-core`, the engine of the
 * Wicketgate proxy, compiled to WebAssembly. This package connects it to Node's requests and
 * responses: it holds requests back while they stand in line, measures how long the app takes
 * to answer, and sends the waiting page.
 */

import { randomBytes } from 'node:crypto';
import type { IncomingMessage, ServerResponse } from 'node:http';
import { createRequire } from 'node:module';
import type * as Engine from '../engine/wicketgate_wasm.js';

const { WicketGate } = createRequire(import.meta.url)('../engine/wicketgate_wasm.js') as typeof Engine;

export type { Count, Lane, Stats } from '../engine/wicketgate_wasm.js';

export interface WicketOptions {
  /** How many requests the app can work on at once. Default 2. For work that keeps the CPU
   *  busy in one Node process that is 1; for work that waits for a database, the size of its pool. */
  capacity?: number;
  /** `observe` (the default) makes nobody wait and counts who would have. `protect` acts on it. */
  mode?: 'observe' | 'protect';
  /** Signs the cookies. Set it, and keep it the same, or visitors start again after a restart. */
  secret?: string;
  /** Share of the app's time that may be used, 0 to 1. Default 0.7. */
  target?: number;
  /** Most of that time strangers may use together, 0 to 1. Default 0.4. */
  strangers?: number;
  /** What to do with requests your `lane` function puts in the `collector` lane: give them a
   *  small share (`limit`, the default) or refuse them (`block`). */
  collectors?: 'limit' | 'block';
  /** Size of that share, 0 to 1. Default 0.1. */
  collectorsShare?: number;
  /** More paths that never wait, such as `/health` or `/feeds/**`. `*` stands for part of one
   *  segment, `**` for any number of segments. */
  open?: string[];
  /** Trust `X-Forwarded-For` and `X-Forwarded-Proto`. Only behind a proxy that sets them. */
  trustProxy?: boolean;
  /** For requests whose visitor you know, such as signed-in users: return `regular`. */
  lane?: (req: IncomingMessage) => Engine.Lane | null | undefined;
  /** Do not warn when there is no `secret`. */
  silent?: boolean;
}

export type NextFunction = (err?: unknown) => void;

/** Express and Connect middleware. */
export interface WicketMiddleware {
  (req: IncomingMessage, res: ServerResponse, next: NextFunction): void;
  /** What the gate has seen so far. */
  stats(): Engine.Stats;
  setMode(mode: 'observe' | 'protect'): void;
}

const now = (): number => performance.now();

/** The address the visitor comes from. With `trustProxy`, the last one a proxy added. */
function addressOf(req: IncomingMessage, trustProxy: boolean): string | undefined {
  const forwarded = trustProxy ? req.headers['x-forwarded-for'] : undefined;
  const last = (Array.isArray(forwarded) ? forwarded.join(',') : forwarded)?.split(',').pop()?.trim();
  return last || req.socket?.remoteAddress;
}

export function wicketgate(options: WicketOptions = {}): WicketMiddleware {
  const { secret, silent, lane, trustProxy = false, ...rest } = options;
  if (!secret && !silent) {
    console.warn('[wicketgate] There is no `secret`, so visitors who have waited will have to wait again after a restart.');
  }
  const gate = new WicketGate({ ...rest, secret: secret || randomBytes(32) }, now());
  /** What to do with those in line once it is their turn. */
  const line = new Map<number, () => void>();
  let timer: NodeJS.Timeout | undefined;

  /** After everything that may have moved the line. */
  function wake(): void {
    for (const token of gate.called()) {
      const go = line.get(token);
      line.delete(token);
      go?.();
    }
    clearTimeout(timer);
    const at = gate.nextTick();
    if (at !== undefined) {
      timer = setTimeout(() => {
        gate.tick(now());
        wake();
      }, Math.max(1, at - now()));
      timer.unref();
    }
  }

  const middleware = ((req, res, next) => {
    const { headers } = req;
    const greeting = gate.arrive(
      {
        method: req.method ?? 'GET',
        // A proxy may send the whole address in the request line.
        url: (('originalUrl' in req && (req.originalUrl as string)) || req.url || '/').replace(/^https?:\/\/[^/?]*/i, '') || '/',
        ip: addressOf(req, trustProxy),
        userAgent: headers['user-agent'],
        accept: headers.accept,
        cookie: headers.cookie,
        https: trustProxy && headers['x-forwarded-proto'] ? headers['x-forwarded-proto'] === 'https' : 'encrypted' in req.socket,
        lane: lane?.(req),
      },
      now(),
      Date.now(),
    );
    if (greeting.act === 'reply') {
      for (const [name, value] of greeting.headers!) res.setHeader(name, value);
      res.statusCode = greeting.status!;
      res.end(req.method === 'HEAD' ? undefined : greeting.body);
      wake();
      return;
    }

    const token = greeting.token!;
    const before = res.socket?.bytesWritten ?? 0;
    let over = false;
    // `close` comes last in every case: sent in full, or given up on by the visitor.
    res.once('close', () => {
      if (over) return;
      over = true;
      line.delete(token);
      gate.finish(token, Math.max(0, (res.socket?.bytesWritten ?? req.socket?.bytesWritten ?? before) - before), now());
      wake();
    });
    watch(res, greeting.cookie, (status) => {
      gate.answered(token, status, now());
      wake();
    });
    if (greeting.act === 'go') next();
    else line.set(token, () => !over && next());
    wake();
  }) as WicketMiddleware;

  middleware.stats = () => gate.stats(now());
  middleware.setMode = (mode) => gate.setMode(mode);
  return middleware;
}

/** Calls `answered` when the app starts its answer, and adds the cookie if that is a page. */
function watch(res: ServerResponse, cookie: string | undefined, answered: (status: number) => void): void {
  const writeHead = res.writeHead as (...args: unknown[]) => ServerResponse;
  let first = true;
  res.writeHead = function (this: ServerResponse, ...args: unknown[]): ServerResponse {
    if (!first) return writeHead.apply(this, args);
    first = false;
    if (cookie && isPage(this, args[args.length - 1])) this.appendHeader('set-cookie', cookie);
    const sent = writeHead.apply(this, args);
    answered(this.statusCode);
    return sent;
  } as typeof res.writeHead;
}

/** Whether the answer is HTML, by the headers set so far or those handed to `writeHead`. */
function isPage(res: ServerResponse, extra: unknown): boolean {
  let type: unknown = res.getHeader('content-type');
  if (Array.isArray(extra)) {
    const pairs: unknown[][] = Array.isArray(extra[0]) ? extra : extra.flatMap((name, i) => (i % 2 ? [] : [[name, extra[i + 1]]]));
    type = pairs.find(([name]) => String(name).toLowerCase() === 'content-type')?.[1] ?? type;
  } else if (extra && typeof extra === 'object') {
    type = Object.entries(extra).find(([name]) => name.toLowerCase() === 'content-type')?.[1] ?? type;
  }
  return String(type ?? '').startsWith('text/html');
}

export default wicketgate;
