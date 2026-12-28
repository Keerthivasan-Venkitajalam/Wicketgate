// A Node app with the gate in it. Every page is fetched from the simulated site, which is this
// app's database, so to speak. Build adapters/node first.
import { Agent, createServer, request } from 'node:http';
import { guard } from '../../adapters/node/dist/http.js';

const { ORIGIN, PORT, MODE, CAPACITY } = process.env;
const agent = new Agent({ keepAlive: true });
const app = guard(
  (req, res) => {
    const work = request(ORIGIN + req.url, { agent }, (page) => {
      res.writeHead(page.statusCode, { 'content-type': page.headers['content-type'] });
      page.pipe(res);
    });
    work.on('error', () => (res.headersSent ? res.destroy() : res.writeHead(502).end()));
    // Nobody is waiting for it any more.
    res.on('close', () => work.destroy());
    work.end();
  },
  { mode: MODE, capacity: Number(CAPACITY), secret: 'load test', trustProxy: true },
);
createServer((req, res) => {
  if (req.url === '/wicketgate-stats') res.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify(app.stats()));
  else app(req, res);
}).listen(Number(PORT), '127.0.0.1');
process.stdin.on('end', () => process.exit()).resume();
