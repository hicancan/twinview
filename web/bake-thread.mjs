import {inflateSection} from './pack.mjs';

// This realm never requests a device or fetches a wasm. Both entry points bind the
// module compiled by the page. A backend retry may reuse the same geometry producer.
export function runBaker(initSync, DetailBaker, port = self, inflate = inflateSection) {
  let phase='new', manifest, baker, rank=null, held=false;
  const queue=new Map(), warm=new Map(), outstanding=new Set(), known=new Set();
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
  // Two credits cover *both* concurrent stateless inflates and unacknowledged
  // stateful bakes. A held gesture can't leave an open-ended worker backlog.
  function first(items) {
    let best, order=Infinity;
    for(const [id,item] of items){
      const n=rank===null ? 0 : rank.get(id);
      if(n!==undefined && n<order){best=item;order=n;if(!n)break;}
    }
    return best;
  }
  function prune(){
    if(rank===null)return;
    const ids=[];
    for(const map of [queue,warm])for(const [id,job] of map){
      // An inflate already in flight still holds its credit. Re-evaluate at
      // completion; the user may revisit the tile before those bytes arrive.
      if(rank.has(id) || job.decoding)continue;
      map.delete(id);known.delete(id);ids.push(id);
    }
    if(ids.length)port.postMessage({kind:'skipped',ids});
  }
  function pump(){
    if(phase!=='details'||held)return;
    try {
      while(outstanding.size+warm.size<2){
        const job=first(queue);
        if(!job)break;
        queue.delete(job.id);warm.set(job.id,job);job.decoding=true;
        const compressed=job.wire;delete job.wire;
        inflate(compressed,job.span.raw_length,job.span.offset).then(raw=>{
          if(phase!=='details')return;
          job.decoding=false;
          if(rank!==null && !rank.has(job.id)){
            warm.delete(job.id);known.delete(job.id);
            port.postMessage({kind:'skipped',ids:[job.id]});
          } else job.raw=raw;
          pump();
        },fail);
      }
      // Bake one at a time in current priority order. Async inflate completion
      // order is not the camera priority and does not determine roof ownership.
      for(let job; (job=first(warm)) && !job.decoding;){
        warm.delete(job.id);
        outstanding.add(job.id);
        sendPacket('detail',(baker.stream_bake ?? baker.bake).call(baker,job.id,job.raw),{id:job.id});
      }
    } catch(error){fail(error);}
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
        const raw = await inflate(m.bytes,s.raw_length,s.offset);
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
        baker.set_palette(await inflate(m.bytes,s.raw_length,s.offset));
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
        for(const id of m.ids){
          const span=manifest.chunks[id], offset=span.offset-base;
          queue.set(id,{id,span,wire:m.bytes.subarray(offset,offset+span.length)});
        }
        prune();pump();return;
      }
      case 'view':
        if(phase!=='details' || !Array.isArray(m.ids))break;
        rank=new Map(m.ids.map((id,i)=>[id,i]));
        prune();pump();return;
      case 'hold':
        if(phase!=='details' || typeof m.value!=='boolean')break;
        held=m.value;pump();return;
      case 'ack':
        if(phase!=='details' || !outstanding.size || outstanding.values().next().value!==m.id)break;
        outstanding.delete(m.id);
        // Old packaged WASM retains all decoded sections. Only the stateless
        // ABI allows a subsequent request after an eviction.
        if(typeof baker.stream_bake==='function')known.delete(m.id);
        pump();return;
    }
    throw Error(`Unexpected ${m.kind} while geometry worker is ${phase}`);
  }
  port.onmessage = ({data}) => { void message(data).catch(fail); };
}
