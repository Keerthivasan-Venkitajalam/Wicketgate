/** A real server on a free port, and requests to it. */

import { Agent, createServer, request } from 'node:http';
import type { IncomingHttpHeaders, IncomingMessage, RequestListener, ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';
import type { TestContext } from 'node:test';

export interface Answer {
  status: number;
  headers: IncomingHttpHeaders;
  body: string;
}

export interface Asked extends Promise<Answer> {
  /** The visitor closes the tab. */
  leave(): void;
}

export async function serve(t: TestContext, listener: RequestListener) {
  const server = createServer(listener);
  await new Promise<void>((up) => server.listen(0, '127.0.0.1', up));
  const { port } = server.address() as AddressInfo;
  const agent = new Agent({ keepAlive: true });
  t.after(() => {
    agent.destroy();
    server.closeAllConnections();
    server.close();
  });
  return (path: string, headers: Record<string, string> = {}, method = 'GET'): Asked => {
    const req = request({ port, path, method, agent, headers: { accept: 'text/html', 'user-agent': 'Firefox', ...headers } });
    const answer = new Promise<Answer>((resolve, reject) => {
      req.on('error', reject);
      req.on('response', (res) => {
        let body = '';
        res.setEncoding('utf8').on('data', (d) => (body += d)).on('end', () => resolve({ status: res.statusCode!, headers: res.headers, body }));
      });
      req.end();
    });
    return Object.assign(answer, { leave: () => void req.destroy() });
  };
}

/** Requests that are in the app now, and a way to answer them. */
export class Held {
  readonly paths: string[] = [];
  private readonly open: ServerResponse[] = [];
  private watching: (() => void)[] = [];

  readonly handler = (req: IncomingMessage, res: ServerResponse): void => {
    this.paths.push(req.url!);
    this.open.push(res);
    this.watching.splice(0).forEach((f) => f());
  };

  /** Until so many requests have reached the app. */
  async reached(n: number): Promise<void> {
    while (this.paths.length < n) await new Promise<void>((f) => this.watching.push(f));
  }

  answer(i: number, body = '<p>done'): void {
    this.open[i]!.setHeader('content-type', 'text/html; charset=utf-8');
    this.open[i]!.end(body);
  }
}

export const pause = (ms: number): Promise<void> => new Promise((f) => setTimeout(f, ms));

/** Until something is so, for at most two seconds. */
export async function until(so: () => boolean): Promise<void> {
  for (let i = 0; !so(); i++) {
    if (i > 400) throw new Error(`never happened: ${so}`);
    await pause(5);
  }
}
