#!/usr/bin/env node
// UX-2: fail when frontend/mock/backend command surfaces drift.
// Compares: crates/gui/commands.txt == lib.rs generate_handler ==
// capability allow-* == api.ts call() names == mock.ts mockInvoke cases.
// Zero deps. Exit 1 with a diff listing on any mismatch.
import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
const read = (p) => readFileSync(resolve(root, p), 'utf8');
const set = (a) => new Set(a);

const manifest = set(read('crates/gui/commands.txt').split(/\r?\n/).map((s) => s.trim()).filter(Boolean));

const lib = read('crates/gui/src/lib.rs');
const handlerBlock = lib.match(/generate_handler!\[([\s\S]*?)\]/)?.[1] ?? '';
const handler = set(handlerBlock.split(',').map((s) => s.trim()).filter(Boolean));

const cap = JSON.parse(read('crates/gui/capabilities/default.json'));
const capability = set((cap.permissions ?? []).filter((p) => p.startsWith('allow-')).map((p) => p.slice(6).replaceAll('-', '_')));

const apiSrc = read('apps/desktop/src/api.ts');
const api = set([...apiSrc.matchAll(/\bcall(?:<[^>]*>)?\(\s*'([a-z_]+)'/g)].map((m) => m[1]));

const mockSrc = read('apps/desktop/src/mock.ts');
const mockBlock = mockSrc.slice(mockSrc.indexOf('export async function mockInvoke'));
const mock = set([...mockBlock.matchAll(/case '([a-z_]+)':/g)].map((m) => m[1]));

const surfaces = { manifest, handler, capability, api, mock };
const all = new Set(Object.values(surfaces).flatMap((s) => [...s]));
let failed = false;
for (const name of [...all].sort()) {
  const missing = Object.entries(surfaces).filter(([, s]) => !s.has(name)).map(([k]) => k);
  if (missing.length) {
    failed = true;
    console.error(`drift: ${name} missing from ${missing.join(', ')}`);
  }
}
if (failed) process.exit(1);
console.log(`command parity ok: ${manifest.size} commands across manifest/handler/capability/api/mock`);
