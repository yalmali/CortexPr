#!/usr/bin/env node
// UX-2 minimal smoke (zero deps, no second harness): serve the built
// frontend locally and assert the shell + JS bundle load. Real browser
// rendering is covered by qa-research's manual/native smoke; this guards
// dist/index/assets regressions in CI without a Playwright download.
// Usage: npm --prefix apps/desktop run build && npm --prefix apps/desktop run smoke
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { dirname, extname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const dist = resolve(dirname(fileURLToPath(import.meta.url)), '../dist');
const html = await readFile(resolve(dist, 'index.html'), 'utf8').catch(() => {
  console.error('smoke: apps/desktop/dist/index.html missing — run `npm --prefix apps/desktop run build` first');
  process.exit(1);
});
const server = createServer(async (req, res) => {
  try {
    const url = new URL(req.url ?? '/', 'http://127.0.0.1');
    const path = url.pathname === '/' ? '/index.html' : url.pathname;
    const body = await readFile(resolve(dist, '.' + path));
    const type = extname(path) === '.js' ? 'text/javascript' : extname(path) === '.css' ? 'text/css' : 'text/html';
    res.writeHead(200, { 'content-type': type }).end(body);
  } catch {
    res.writeHead(404).end();
  }
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const base = `http://127.0.0.1:${server.address().port}`;
try {
  const page = await (await fetch(base + '/')).text();
  if (!page.includes('id="root"')) throw new Error('index.html missing #root');
  const rawAsset = page.match(/src="([^"]+\.js)"/)?.[1];
  if (!rawAsset) throw new Error('no JS asset referenced');
  const asset = '/' + rawAsset.replace(/^\.\//, '');
  const js = await (await fetch(base + asset)).text();
  if (js.length < 10_000) throw new Error(`JS bundle suspiciously small (${js.length} B)`);
  console.log(`smoke ok: shell + ${asset} (${js.length} B) served`);
} finally {
  server.close();
}
