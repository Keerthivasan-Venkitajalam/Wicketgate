/**
 * Express/Connect convenience entry point.
 *
 * The core {@link wicketgate} factory already returns an Express-style
 * `(req, res, next)` middleware, so this module is a thin re-export for people
 * who prefer an Express-flavored import path:
 *
 * ```ts
 * import { wicketgate } from '@wicketgate/node/express';
 * app.use(wicketgate({ mode: 'protect', secret: process.env.WICKET_SECRET }));
 * ```
 *
 * It adds no dependency on Express itself — the middleware is structurally
 * compatible with Express, Connect and the bare `node:http` request/response.
 */

export { wicketgate, wicketgate as default } from './index.js';
export type {
  WicketOptions,
  WicketMiddleware,
  WicketRequest,
  WicketResponse,
  WicketStats,
  RouteStat,
  Cost,
  Mode,
  NextFunction,
} from './index.js';
