/**
 * @wicketgate/node — cost-aware rate limiting for in-process Node apps.
 *
 * This is a lightweight JavaScript *sibling* of the Wicketgate reverse proxy
 * (the full, measured engine is the Rust program in this repository). It
 * implements the same idea — when the server is short of capacity, cheap
 * requests and already-browsing visitors go first while brand-new strangers
 * get a brief, no-JavaScript wait — as Express/Connect middleware you can add
 * to an app that cannot put a separate proxy in front of it.
 *
 * No CAPTCHA, no client-side JavaScript, no account. A signed cookie lets a
 * visitor who already waited be favored next time.
 */

import { createHmac, randomBytes, timingSafeEqual } from 'node:crypto';

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/** The minimal request shape this middleware reads. `http.IncomingMessage`
 *  and an Express `Request` both satisfy it structurally. */
export interface WicketRequest {
  url?: string | undefined;
  method?: string | undefined;
  headers: Record<string, string | string[] | undefined>;
}

/** The minimal response shape this middleware writes. `http.ServerResponse`
 *  and an Express `Response` both satisfy it structurally. */
export interface WicketResponse {
  statusCode: number;
  headersSent?: boolean;
  setHeader(name: string, value: string | number | readonly string[]): unknown;
  getHeader?(name: string): unknown;
  end(chunk?: unknown): unknown;
  on(event: string, listener: (...args: unknown[]) => void): unknown;
}

export type NextFunction = (err?: unknown) => void;

/** How a route is classified when the server is short of capacity. */
export type Cost = 'cheap' | 'expensive';

/** Operating mode. `observe` never blocks; `protect` enforces the gate. */
export type Mode = 'observe' | 'protect';

export interface WicketOptions {
  /** Maximum requests allowed in flight before the gate starts favoring.
   *  A good first guess is the number of CPU cores the app may use. Default 8. */
  capacity?: number;
  /** `observe` (default) records what *would* have been gated but blocks
   *  nothing. `protect` sends new strangers the waiting page when over budget. */
  mode?: Mode;
  /** Secret used to sign the returning-visitor cookie. Set a stable value in
   *  production; if omitted an ephemeral per-process secret is generated (and a
   *  one-time warning is printed) so cookies work but do not survive a restart. */
  secret?: string;
  /** How long, in milliseconds, a waiting stranger is asked to wait. Drives the
   *  `Retry-After` header and the page's `<meta http-equiv="refresh">`.
   *  Default 4000. */
  patienceMs?: number;
  /** Optional explicit cost classifier. When provided it overrides the
   *  automatic per-route latency measurement. */
  cost?: (req: WicketRequest) => Cost;
  /** Automatic classifier threshold: a measured route whose EWMA latency is at
   *  or above this many milliseconds is treated as `expensive`. Default 150. */
  expensiveMs?: number;
  /** What to assume for a route that has not been measured yet. Default
   *  `expensive` — when nothing is known, protect the server. */
  unknownCost?: Cost;
  /** EWMA smoothing factor in (0, 1] for per-route latency. Default 0.3. */
  ewmaAlpha?: number;
  /** Paths that are never gated (robots.txt, health checks, git, …). An entry
   *  ending in `/` matches by prefix; a plain string matches exactly; a RegExp
   *  is tested against the path. Defaults to robots.txt and /.well-known/. */
  openPaths?: Array<string | RegExp>;
  /** How long a returning-visitor cookie stays valid, in ms. Default 1 hour. */
  cookieTtlMs?: number;
  /** Add the `Secure` attribute to the cookie. Default false so it works on
   *  plain-HTTP localhost; set true behind HTTPS in production. */
  cookieSecure?: boolean;
  /** Name of the returning-visitor cookie. Default `wicket`. */
  cookieName?: string;
  /** Suppress the one-time warning printed when no `secret` is supplied. */
  silent?: boolean;
}

export interface RouteStat {
  /** Exponentially-weighted moving average of measured latency, ms. */
  ewmaMs: number;
  /** Number of completed requests measured for this route shape. */
  samples: number;
  /** How this route is currently classified by the automatic classifier. */
  cost: Cost;
}

export interface WicketStats {
  mode: Mode;
  capacity: number;
  /** Requests currently in flight (admitted and not yet finished). */
  inflight: number;
  /** Requests admitted through the gate. */
  admitted: number;
  /** Requests actually sent the waiting page (protect mode only). */
  gated: number;
  /** Requests that WOULD have been gated in protect mode (counted in both
   *  modes; in observe mode they are admitted anyway). */
  wouldGate: number;
  /** Admitted requests broken down by why they were let in. */
  byReason: {
    open: number;
    underBudget: number;
    cheap: number;
    returning: number;
  };
  /** Per-route-shape cost table, keyed by `"METHOD /shape"`. */
  routes: Record<string, RouteStat>;
}

/** The middleware returned by {@link wicketgate}, with inspection helpers. */
export interface WicketMiddleware {
  (req: WicketRequest, res: WicketResponse, next: NextFunction): void;
  /** A snapshot of what the gate has seen so far. */
  stats(): WicketStats;
  /** Reset all counters and learned route costs (mainly for tests). */
  reset(): void;
}

// ---------------------------------------------------------------------------
// Internals
// ---------------------------------------------------------------------------

interface RouteState {
  ewmaMs: number;
  samples: number;
}

const COOKIE_PREFIX = 'v1';

function normalizeSegment(seg: string): string {
  if (seg === '') return seg;
  // Pure number, or a long hex / id-looking token, becomes a placeholder so
  // `/user/42/commit/9f3c…` and `/user/99/commit/77ab…` share one cost.
  if (/^\d+$/.test(seg)) return '#';
  if (/^[0-9a-f]{8,}$/i.test(seg)) return '#';
  if (/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(seg)) return '#';
  return seg;
}

function pathOf(url: string | undefined): string {
  const raw = url ?? '/';
  const q = raw.indexOf('?');
  const h = raw.indexOf('#');
  let end = raw.length;
  if (q >= 0) end = Math.min(end, q);
  if (h >= 0) end = Math.min(end, h);
  const path = raw.slice(0, end);
  return path === '' ? '/' : path;
}

function routeShape(method: string, path: string): string {
  const segs = path.split('/').map(normalizeSegment);
  return `${method.toUpperCase()} ${segs.join('/') || '/'}`;
}

function toBuf(s: string): Buffer {
  return Buffer.from(s, 'utf8');
}

function constantTimeEqual(a: string, b: string): boolean {
  const ab = toBuf(a);
  const bb = toBuf(b);
  if (ab.length !== bb.length) return false;
  return timingSafeEqual(ab, bb);
}

// ---------------------------------------------------------------------------
// Factory
// ---------------------------------------------------------------------------

export function wicketgate(options: WicketOptions = {}): WicketMiddleware {
  const capacity = Math.max(1, options.capacity ?? 8);
  const mode: Mode = options.mode ?? 'observe';
  const patienceMs = Math.max(0, options.patienceMs ?? 4000);
  const retryAfterSec = Math.max(1, Math.ceil(patienceMs / 1000));
  const expensiveMs = Math.max(0, options.expensiveMs ?? 150);
  const unknownCost: Cost = options.unknownCost ?? 'expensive';
  const alpha = clamp01(options.ewmaAlpha ?? 0.3);
  const cookieTtlMs = Math.max(1, options.cookieTtlMs ?? 60 * 60 * 1000);
  const cookieSecure = options.cookieSecure ?? false;
  const cookieName = options.cookieName ?? 'wicket';
  const classifier = options.cost;

  let secret = options.secret;
  if (!secret) {
    secret = randomBytes(32).toString('base64url');
    if (!options.silent) {
      // eslint-disable-next-line no-console
      console.warn(
        '[wicketgate] No `secret` given — using a random per-process secret. ' +
          'Returning-visitor cookies will not survive a restart. Set `secret` in production.',
      );
    }
  }
  const signingKey: string = secret;

  const openPaths: Array<string | RegExp> = options.openPaths ?? ['/robots.txt', '/.well-known/'];

  const routes = new Map<string, RouteState>();
  let inflight = 0;
  let admitted = 0;
  let gated = 0;
  let wouldGate = 0;
  const byReason = { open: 0, underBudget: 0, cheap: 0, returning: 0 };

  // -- cookie -------------------------------------------------------------

  function sign(payload: string): string {
    return createHmac('sha256', signingKey).update(payload).digest('base64url');
  }

  function mintCookieValue(now: number): string {
    const nonce = randomBytes(9).toString('base64url');
    const payload = `${COOKIE_PREFIX}.${now}.${nonce}`;
    return `${payload}.${sign(payload)}`;
  }

  function cookieIsValid(value: string, now: number): boolean {
    const parts = value.split('.');
    if (parts.length !== 4) return false;
    const [ver, issuedRaw, nonce, mac] = parts as [string, string, string, string];
    if (ver !== COOKIE_PREFIX) return false;
    const payload = `${ver}.${issuedRaw}.${nonce}`;
    if (!constantTimeEqual(mac, sign(payload))) return false;
    const issued = Number(issuedRaw);
    if (!Number.isFinite(issued)) return false;
    if (now - issued > cookieTtlMs) return false;
    if (issued - now > 60_000) return false; // issued implausibly in the future
    return true;
  }

  function readCookie(req: WicketRequest): string | undefined {
    const header = req.headers['cookie'];
    const raw = Array.isArray(header) ? header.join('; ') : header;
    if (!raw) return undefined;
    for (const pair of raw.split(';')) {
      const eq = pair.indexOf('=');
      if (eq < 0) continue;
      const name = pair.slice(0, eq).trim();
      if (name === cookieName) return pair.slice(eq + 1).trim();
    }
    return undefined;
  }

  function serializeCookie(value: string): string {
    const attrs = [
      `${cookieName}=${value}`,
      'Path=/',
      'HttpOnly',
      'SameSite=Lax',
      `Max-Age=${Math.floor(cookieTtlMs / 1000)}`,
    ];
    if (cookieSecure) attrs.push('Secure');
    return attrs.join('; ');
  }

  // -- cost ---------------------------------------------------------------

  function costOfShape(shape: string): Cost {
    const r = routes.get(shape);
    if (!r || r.samples === 0) return unknownCost;
    return r.ewmaMs < expensiveMs ? 'cheap' : 'expensive';
  }

  function classify(req: WicketRequest, shape: string): Cost {
    if (classifier) return classifier(req) === 'cheap' ? 'cheap' : 'expensive';
    return costOfShape(shape);
  }

  function recordCost(shape: string, ms: number): void {
    const r = routes.get(shape);
    if (!r) {
      routes.set(shape, { ewmaMs: ms, samples: 1 });
      return;
    }
    r.ewmaMs = alpha * ms + (1 - alpha) * r.ewmaMs;
    r.samples += 1;
  }

  // -- open-path matching -------------------------------------------------

  function isOpen(path: string): boolean {
    for (const entry of openPaths) {
      if (typeof entry === 'string') {
        if (entry.endsWith('/')) {
          if (path === entry || path.startsWith(entry)) return true;
        } else if (path === entry) {
          return true;
        }
      } else if (entry.test(path)) {
        return true;
      }
    }
    return false;
  }

  // -- the decision -------------------------------------------------------

  type Reason = 'open' | 'underBudget' | 'cheap' | 'returning' | 'gate';

  function decide(req: WicketRequest, path: string, shape: string, now: number): Reason {
    if (isOpen(path)) return 'open';
    if (inflight < capacity) return 'underBudget';
    // Over budget: cheap pages keep flowing, returning visitors are favored,
    // brand-new strangers wait.
    if (classify(req, shape) === 'cheap') return 'cheap';
    const cookie = readCookie(req);
    if (cookie && cookieIsValid(cookie, now)) return 'returning';
    return 'gate';
  }

  // -- admit / gate -------------------------------------------------------

  function admit(
    req: WicketRequest,
    res: WicketResponse,
    next: NextFunction,
    reason: Exclude<Reason, 'gate'>,
    shape: string,
  ): void {
    admitted += 1;
    byReason[reason] += 1;
    inflight += 1;
    const start = Date.now();
    let settled = false;
    const done = (): void => {
      if (settled) return;
      settled = true;
      inflight -= 1;
      recordCost(shape, Date.now() - start);
    };
    res.on('finish', done);
    res.on('close', done);
    next();
  }

  function waitingPage(): string {
    return (
      '<!doctype html>\n' +
      '<html lang="en">\n<head>\n' +
      '<meta charset="utf-8">\n' +
      '<meta name="viewport" content="width=device-width, initial-scale=1">\n' +
      `<meta http-equiv="refresh" content="${retryAfterSec}">\n` +
      '<title>One moment, please</title>\n' +
      '<style>\n' +
      ':root{color-scheme:light dark}\n' +
      'body{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;' +
      'font:16px/1.5 system-ui,-apple-system,Segoe UI,Roboto,sans-serif;background:#f6f7f9;color:#1a1a1a}\n' +
      '@media (prefers-color-scheme:dark){body{background:#0f1115;color:#e7e9ee}}\n' +
      'main{max-width:30rem;padding:2rem;text-align:center}\n' +
      'h1{font-size:1.4rem;margin:0 0 .75rem}\n' +
      'p{margin:.5rem 0}\n' +
      '.small{opacity:.65;font-size:.85rem}\n' +
      '</style>\n</head>\n<body>\n<main>\n' +
      '<h1>One moment, please</h1>\n' +
      `<p>This site is busy, so visitors are taking turns. This page will continue by itself in about ${retryAfterSec} second${retryAfterSec === 1 ? '' : 's'} — no need to do anything.</p>\n` +
      '<p class="small">No JavaScript, no puzzle. If it does not continue, reload the page.</p>\n' +
      '</main>\n</body>\n</html>\n'
    );
  }

  function gate(res: WicketResponse, now: number): void {
    gated += 1;
    if (res.headersSent) {
      res.end();
      return;
    }
    res.statusCode = 503;
    res.setHeader('Retry-After', String(retryAfterSec));
    res.setHeader('Content-Type', 'text/html; charset=utf-8');
    res.setHeader('Cache-Control', 'no-store');
    res.setHeader('Set-Cookie', serializeCookie(mintCookieValue(now)));
    res.end(waitingPage());
  }

  // -- the middleware -----------------------------------------------------

  const middleware = function wicketgateMiddleware(
    req: WicketRequest,
    res: WicketResponse,
    next: NextFunction,
  ): void {
    const now = Date.now();
    const path = pathOf(req.url);
    const shape = routeShape(req.method ?? 'GET', path);
    const reason = decide(req, path, shape, now);

    if (reason === 'gate') {
      wouldGate += 1;
      if (mode === 'protect') {
        gate(res, now);
        return;
      }
      // observe: record what would have happened, but let it through.
      admit(req, res, next, 'underBudget', shape);
      return;
    }

    admit(req, res, next, reason, shape);
  } as WicketMiddleware;

  middleware.stats = function stats(): WicketStats {
    const routeOut: Record<string, RouteStat> = {};
    for (const [key, r] of routes) {
      routeOut[key] = {
        ewmaMs: Math.round(r.ewmaMs * 100) / 100,
        samples: r.samples,
        cost: costOfShape(key),
      };
    }
    return {
      mode,
      capacity,
      inflight,
      admitted,
      gated,
      wouldGate,
      byReason: { ...byReason },
      routes: routeOut,
    };
  };

  middleware.reset = function reset(): void {
    routes.clear();
    inflight = 0;
    admitted = 0;
    gated = 0;
    wouldGate = 0;
    byReason.open = 0;
    byReason.underBudget = 0;
    byReason.cheap = 0;
    byReason.returning = 0;
  };

  return middleware;
}

function clamp01(n: number): number {
  if (!Number.isFinite(n) || n <= 0) return 0.3;
  if (n > 1) return 1;
  return n;
}

export default wicketgate;
