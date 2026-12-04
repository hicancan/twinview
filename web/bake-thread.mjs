import {inflateSection} from './pack.mjs';

// Each backend has a literal module entry so static builds/bundlers retain its glue.
// Reuse the already compiled module; never fetch the renderer wasm a second time.
export function runBaker(initSync,DetailBaker) {
  let baker, chunks, busy=false, credits=2;
  const runs=[];
  async function pump(){
    if (busy || !baker) return;
    busy=true;
    try {
      while (credits && runs.length) {
        const run=runs[0], id=run.ids[run.cursor++], s=chunks[id];
        const start=s.offset-run.base;
        const decoded=await inflateSection(run.bytes.subarray(start,start+s.length),s.raw_length,s.offset);
        const tile=baker.bake(id,decoded);
        try {
          const fields=Array.from({length:5},(_,i)=>tile.take(i));
          const header=tile.header(), strides=tile.strides();
          credits--;
          self.postMessage({id,header,fields,strides},fields.map(b=>b.buffer));
        } finally {tile.free();}
        if (run.cursor===run.ids.length) runs.shift();
      }
    } catch (e) {self.postMessage({error:String(e?.stack??e)});self.close();}
    finally {busy=false;}
  }
  self.onmessage=({data:m})=>{
    try {
      if (m.kind==='init') {
        initSync({module:m.module});
        chunks=JSON.parse(m.raw).chunks;
        baker=new DetailBaker(m.raw,m.eager,m.palette);
        self.postMessage({ready:true});
      } else if(m.kind==='run'){
        runs.push({ids:m.ids,cursor:0,base:chunks[m.ids[0]].offset,bytes:m.bytes});
      } else if(m.kind==='ack') credits++;
      void pump();
    } catch (e) {self.postMessage({error:String(e?.stack??e)});self.close();}
  };
}
