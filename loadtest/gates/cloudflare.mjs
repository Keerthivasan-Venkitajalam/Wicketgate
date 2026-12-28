// The Cloudflare Worker in workerd, on this computer. Build adapters/cloudflare first, and
// `npm install` there.
import { start } from '../../adapters/cloudflare/test/local.mjs';

const { ORIGIN, PORT, MODE, CAPACITY } = process.env;
const { worker } = await start(
  { ORIGIN, MODE, CAPACITY, WICKET_SECRET: 'load test', IP_HEADER: 'x-forwarded-for', STATS_PATH: '/wicketgate-stats' },
  { port: Number(PORT) },
);
process.stdin.on('end', () => worker.dispose().then(() => process.exit())).resume();
