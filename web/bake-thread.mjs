import {inflateSection} from './pack.mjs';

// This realm never requests a device or fetches a wasm. Both entry points bind the
// module compiled by the page. A backend retry may reuse the same geometry producer.
export function runBaker(initSync, DetailBaker, port = self) {
  let phase = 'new', manifest, baker, busy = false;
  const runs = [], outstanding = new Set(), known = new Set();
  function fail(error) {
    if (phase === 'failed') return;
    phase = 'failed';
    port.postMessage({kind:'error', error:String(error?.message ?? error)});
    port.close();
  }
  function sendPacket(kind, object, extra = {}) {
    try {
      const strides = object.strides(), header = object.header();
      const fields = Array.from(strides, (_, i) => object.take(i));
      port.postMessage({kind, header, fields, strides, ...extra}, fields.map(b => b.buffer));
    } finally { object.free(); }
  }
  async function pump() {
    if (busy || phase !== 'details') return;
    busy = true;
    try {
      while (outstanding.size < 2 && runs.length && phase === 'details') {
        const run = runs[0], id = run.ids[run.cursor++], s = manifest.chunks[id];
        const start = s.offset-run.base;
        const raw = await inflateSection(run.bytes.subarray(start,start+s.length),s.raw_length,s.offset);
        outstanding.add(id);
        sendPacket('detail', baker.bake(id,raw), {id});
        if (run.cursor === run.ids.length) runs.shift();
      }
    } catch (error) { fail(error); } finally { busy = false; }
  }
  async function message(m) {
    switch (m.kind) {
      case 'bind':
        if (phase !== 'new') break;
        initSync({module:m.module});
        phase = 'bound'; port.postMessage({kind:'bound'}); return;
      case 'eager': {
        if (phase !== 'bound') break;
        phase = 'preparing';
        manifest = JSON.parse(m.raw);
        const s = manifest.eager;
        const raw = await inflateSection(m.bytes,s.raw_length,s.offset);
        baker = new DetailBaker(m.raw,raw);
        const eager = baker.prepare_eager();
        phase = 'prepared';
        // The window Resource Timing timeline excludes worker subresource requests.
        const resources = globalThis.performance?.getEntriesByType('resource')
          .map(r=>({url:new URL(r.name).pathname, body:r.encodedBodySize, transfer:r.transferSize})) ?? [];
        sendPacket('eager',eager,{resources});
        return;
      }
      case 'palette': {
        if (phase !== 'prepared') break;
        phase = 'loading-palette';
        const s = manifest.palette;
        baker.set_palette(await inflateSection(m.bytes,s.raw_length,s.offset));
        phase = 'details'; port.postMessage({kind:'palette'}); return;
      }
      case 'run': {
        if (phase !== 'details' || !Array.isArray(m.ids) || !m.ids.length) break;
        const base = manifest.chunks[m.ids[0]]?.offset;
        let end = base;
        for (const id of m.ids) {
          const s = manifest.chunks[id];
          if (!Number.isInteger(id) || !s || s.offset !== end || known.has(id))
            throw Error('Invalid or repeated detail in byte range');
          known.add(id); end += s.length;
        }
        if (m.bytes.byteLength !== end-base) throw Error('Incomplete detail byte range');
        runs.push({ids:m.ids, cursor:0, base, bytes:m.bytes});
        void pump(); return;
      }
      case 'ack':
        if (phase !== 'details' || !outstanding.delete(m.id)) break;
        if (m.discard) known.delete(m.id);
        void pump(); return;
    }
    throw Error(`Unexpected ${m.kind} while geometry worker is ${phase}`);
  }
  port.onmessage = ({data}) => { void message(data).catch(fail); };
}
