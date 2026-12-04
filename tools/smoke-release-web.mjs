// Run from a clean npm consumer after installing the shipped tarball offline.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import {attach} from 'twinview';
assert.equal(typeof attach, 'function');
const base = new URL('./node_modules/twinview/', import.meta.url);
// Node's linker validates relative imports; also resolve worker / URL based assets it cannot see.
async function checkRefs(dir) {
  for (const item of await fs.readdir(dir, {withFileTypes: true})) {
    const file = new URL(item.name + (item.isDirectory() ? '/' : ''), dir);
    if (item.isDirectory()) { await checkRefs(file); continue; }
    if (!/\.m?js$/.test(item.name)) continue;
    const code = await fs.readFile(file, 'utf8');
    const refs = /(?:\bfrom\s*|\bimport\s*\(?\s*|\bnew\s+URL\(\s*)['"](\.\.?\/[^'"?#]+)['"]/g;
    for (const [, ref] of code.matchAll(refs)) await fs.access(new URL(ref,file));
  }
}
await checkRefs(base);
for (const variant of ['webgpu-only','dual']) {
  const wasm = await fs.readFile(new URL(`pkg/${variant}/twinview_bg.wasm`, base));
  assert(WebAssembly.validate(wasm), variant);
  const mod = await import(new URL(`pkg/${variant}/twinview.js`, base));
  await mod.default({module_or_path:wasm});
  assert.equal(typeof mod.Viewer?.create, 'function', variant);
}
console.log('Clean npm consumer: entry, relative assets and both WASM modules passed.');
