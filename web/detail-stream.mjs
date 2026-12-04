// CPU geometry is produced by a dedicated WASM instance. The frame thread installs
// at most 1 MiB per call; a partially uploaded tile never replaces its coarse shell.
const MAX_RUN=16, MAX_WIRE=512*1024, PREFETCH=4*1024*1024;
export function detailStream({viewer,reader,manifest,beginWorker,onInstall,onError,now}) {
  let dead=false,failed=false,worker=null,init=null,active=0,reserved=0;
  let wanted=[],camera=null,scheduled=false;
  const requested=new Set(),received=[];
  const fail=e=>{if(!dead && !failed){failed=true;worker?.terminate();onError(String(e));}};
  function plan(){
    if (dead || failed || !worker || scheduled || active>=4 || reserved>=PREFETCH) return;
    const open=new Set(wanted.filter(id=>!requested.has(id)));
    for(const first of wanted){
      if(active>=4 || reserved>=PREFETCH) break;
      if(!open.has(first)) continue;
      // Priority selects the run; extend both ways in file order to coalesce the actual byte range.
      let lo=first,hi=first,size=manifest.chunks[first].length;
      while(hi-lo+1<MAX_RUN && open.has(lo-1) && size+manifest.chunks[lo-1].length<=MAX_WIRE) size+=manifest.chunks[--lo].length;
      while(hi-lo+1<MAX_RUN && open.has(hi+1) && size+manifest.chunks[hi+1].length<=MAX_WIRE) size+=manifest.chunks[++hi].length;
      const ids=[];for(let i=lo;i<=hi;i++){open.delete(i);requested.add(i);ids.push(i);}
      active++;reserved+=size;
      reader.wireRun(ids.map(id=>manifest.chunks[id])).then(bytes=>{
        if(!dead && !failed)worker.postMessage({kind:'run',ids,bytes},[bytes.buffer]);
      }).catch(fail).finally(()=>{active--;plan();});
    }
    scheduled=open.size===0;
  }
  function request(cam){
    if(dead||failed)return;
    if(camera!==cam){camera=cam;wanted=[...viewer.needed(cam)];scheduled=false;}
    if(!wanted.length)return;
    if(!init) init=reader.read(manifest.palette).then(palette=>{
      if(dead)return;
      worker=beginWorker(palette);
      worker.onerror=e=>fail(e.message||'detail Worker failed');
      worker.onmessageerror=()=>fail('invalid detail Worker response');
      worker.onmessage=({data:t})=>{
        if(t.error){fail(t.error);return;}
        if(t.ready){plan();return;}
        if(!requested.has(t.id)||t.fields?.length!==5){fail('unexpected prepared detail');return;}
        received.push({...t,kind:0,offset:0,begun:false});
      };
      plan();
    }).catch(fail);
    else plan();
  }
  function drain(){
    if(dead || failed)return;
    const start=now();let work=0;
    while(received.length && work<4*1024*1024 && now()-start<4){
      const t=received[0];
      if(!t.begun){viewer.begin_detail(t.id,t.header);t.begun=true;}
      while(t.kind<5 && t.offset===t.fields[t.kind].length){t.kind++;t.offset=0;}
      if(t.kind===5){
        viewer.finish_detail();received.shift();reserved-=manifest.chunks[t.id].length;
        onInstall(t.id);worker.postMessage({kind:'ack'});plan();continue;
      }
      const bytes=t.fields[t.kind], stride=t.strides[t.kind];
      const n=Math.min(bytes.length-t.offset,Math.floor((256*1024)/stride)*stride);
      viewer.write_detail(t.kind,t.offset,bytes.subarray(t.offset,t.offset+n));t.offset+=n;work+=n;
    }
  }
  return {request,drain,dispose(){dead=true;worker?.terminate();received.length=0;}};
}

// Construct synchronously so the caller can immediately install error listeners.
// Static literal URLs are intentional: Vite must emit the selected Worker + glue.
export function openBakeWorker(variant,module,raw,eager,palette) {
  const worker=variant==='dual'
    ? new Worker(new URL('./bake-dual.worker.mjs',import.meta.url),{type:'module'})
    : new Worker(new URL('./bake-webgpu-only.worker.mjs',import.meta.url),{type:'module'});
  worker.postMessage({kind:'init',module,raw,eager,palette},[eager.buffer,palette.buffer]);
  return worker;
}
