/**
 * Tiny in-process request/response doubles so the concurrency tests can drive
 * the middleware deterministically — no network, no wall-clock races. A "slow"
 * handler is simulated simply by not calling `res.end()` yet, which keeps the
 * request in flight; a "fast" handler calls `res.end()` synchronously.
 */

import { EventEmitter } from 'node:events';
import type { WicketRequest } from '../src/index.js';

export function mockReq(
  url: string,
  opts: { method?: string; cookie?: string } = {},
): WicketRequest {
  const headers: Record<string, string> = {};
  if (opts.cookie) headers['cookie'] = opts.cookie;
  return { url, method: opts.method ?? 'GET', headers };
}

export class MockRes extends EventEmitter {
  statusCode = 200;
  headersSent = false;
  ended = false;
  readonly headers: Record<string, string | number | readonly string[]> = {};
  private readonly chunks: string[] = [];

  setHeader(name: string, value: string | number | readonly string[]): this {
    this.headers[name.toLowerCase()] = value;
    return this;
  }

  getHeader(name: string): string | number | readonly string[] | undefined {
    return this.headers[name.toLowerCase()];
  }

  end(chunk?: unknown): this {
    if (chunk != null) this.chunks.push(String(chunk));
    if (this.ended) return this;
    this.ended = true;
    this.headersSent = true;
    this.emit('finish');
    return this;
  }

  get body(): string {
    return this.chunks.join('');
  }

  /** The single Set-Cookie string, if any. */
  setCookie(): string | undefined {
    const c = this.headers['set-cookie'];
    if (c == null) return undefined;
    return Array.isArray(c) ? c[0] : String(c);
  }

  /** Just the `name=value` part of the Set-Cookie, ready to replay on a request. */
  cookiePair(): string | undefined {
    const sc = this.setCookie();
    return sc ? sc.split(';')[0] : undefined;
  }
}
