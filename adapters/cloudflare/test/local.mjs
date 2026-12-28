/** Runs the built Worker in workerd, the program Cloudflare runs Workers in, on this computer. */

import { readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { Log, LogLevel, Miniflare, convertV4MiniflareOptions } from 'miniflare';

const build = fileURLToPath(new URL('../build/', import.meta.url));

export async function start(vars, options = {}) {
  // The first one is the Worker itself.
  const files = ['index.js', 'index_bg.js', 'index_bg.wasm', ...readdirSync(`${build}snippets`).map((dir) => `snippets/${dir}/inline0.js`)];
  const worker = new Miniflare(
    convertV4MiniflareOptions({
      log: new Log(LogLevel.ERROR),
      host: '127.0.0.1',
      port: 0,
      // Nothing is asked of Cloudflare.
      cf: false,
      rootPath: build,
      modulesRoot: build,
      modules: files.map((path) => ({ type: path.endsWith('.wasm') ? 'CompiledWasm' : 'ESModule', path })),
      compatibilityDate: '2026-12-01',
      durableObjects: { GATE: 'Gate' },
      bindings: vars,
      ...options,
    }),
  );
  return { worker, url: await worker.ready };
}
