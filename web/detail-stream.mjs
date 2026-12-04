import {preparedCost,residencyPool} from './stream-residency.mjs';

// At most two prepared detail packets are outstanding. A building loses its
// coarse shell only when all fields for its replacement have reached the GPU.
const MAX_RUN = 16, MAX_WIRE = 512*1024, PREFETCH = 4*1024*1024;
export const UPLOAD_SLICE = 256*1024;
export function validatePacket(packet, count) {
  const {fields,strides} = packet;
  if (typeof packet.header !== 'string' || !Array.isArray(fields) || !fields.length ||
      fields.length !== strides?.length || (count !== undefined && fields.length !== count))
    throw Error('Unexpected prepared geometry fields');
  fields.forEach((bytes,i) => {
    const stride = strides[i];
    if (!(bytes instanceof Uint8Array) || !Number.isSafeInteger(stride) ||
        stride <= 0 || stride > UPLOAD_SLICE || bytes.byteLength % stride !== 0)
      throw Error('Invalid prepared geometry stride or length');
  });
}
export function sliceLength(bytesLeft, stride) {
  return Math.min(bytesLeft, Math.floor(UPLOAD_SLICE/stride)*stride);
}

// Static worker URLs allow Vite to emit the matching entry and wasm-bindgen glue.
export function openBakeWorker(variant) {
  return variant === 'dual'
    ? new Worker(new URL('./bake-dual.worker.mjs', import.meta.url),{type:'module'})
    : new Worker(new URL('./bake-webgpu-only.worker.mjs', import.meta.url),{type:'module'});
}

// Install all event handlers before transferring anything, retain terminal errors
// through backend retries and reject pending work promptly on abort/worker failure.
export function geometryChannel(worker) {
  let pending, listener, terminal, stopped = false;
  function stop(error, notify) {
    if (stopped) return;
    stopped = true; terminal = error;
    worker.terminate();
    const slot = pending; pending = null;
    slot?.reject(error);
    if (notify) listener?.error(error);
    listener = null;
  }
  const fail = error => stop(error instanceof Error ? error : Error(String(error)), true);
  worker.onerror = event => fail(event.message || 'Geometry Worker failed to load');
  worker.onmessageerror = () => fail('Invalid geometry Worker response');
  worker.onmessage = ({data:m}) => {
    if (stopped) return;
    try {
      if (m.kind === 'error') throw Error(m.error);
      if (pending && m.kind === pending.reply) {
        if (m.kind === 'eager') validatePacket(m);
        const slot = pending; pending = null; slot.resolve(m); return;
      }
      if (m.kind === 'skipped' && listener?.skipped) { listener.skipped(m.ids); return; }
      if (m.kind === 'detail' && listener) { validatePacket(m,5); listener.item(m); return; }
      throw Error('Unexpected geometry Worker response: '+m.kind);
    } catch (error) { fail(error); }
  };
  function send(m, transfers = []) {
    if (stopped) throw terminal;
    try { worker.postMessage(m,transfers); } catch(error) { fail(error); throw error; }
  }
  function ask(m, reply, transfers = []) {
    return new Promise((resolve,reject) => {
      if (stopped) throw terminal;
      if (pending) throw Error('Overlapping geometry Worker initialization');
      pending = {resolve, reject, reply};
      send(m,transfers);
    });
  }
  return {
    bind: module => ask({kind:'bind',module},'bound'),
    eager: (raw,bytes) => ask({kind:'eager',raw,bytes},'eager',[bytes.buffer]),
    palette: bytes => ask({kind:'palette',bytes},'palette',[bytes.buffer]),
    run: (ids,bytes) => send({kind:'run',ids,bytes},[bytes.buffer]),
    ack: id => send({kind:'ack',id}),
    view: ids => send({kind:'view',ids}),
    hold: value => send({kind:'hold',value}),
    subscribe(item,error,skipped) { listener = {item,error,skipped}; if (terminal) error(terminal); },
    dispose() { stop(Error('Geometry Worker disposed'),false); },
  };
}

// Use real continuous-input hints where available. This API is only a hint;
// absent/unsupported implementations must never disable streaming.
export function inputPending(scheduling=globalThis.navigator?.scheduling) {
  try { return scheduling?.isInputPending?.({includeContinuous:true}) === true; }
  catch { try { return scheduling?.isInputPending?.() === true; } catch { return false; } }
}

export function frameClock() {
  let last=null, samples=[];
  return stamp=>{
    const d=stamp-last;
    if(last!==null && (d<0 || d>250)) samples=[];
    // A missed vsync must not buy back a larger slice on the next frame.
    if(last!==null && d>=4 && d<=42) {
      samples.push(d); if(samples.length>12) samples.shift();
    }
    last=stamp;
    const sorted=[...samples].sort((a,b)=>a-b);
    const period=sorted[Math.floor(sorted.length/4)] ?? 1000/60;
    return stamp+period-Math.max(1,period*.2);
  };
}
const scheduleIdle=typeof globalThis.requestIdleCallback==='function' ?
  f=>globalThis.requestIdleCallback(f) : undefined;
export function detailStream({viewer,reader,manifest,channel,onInstall,onError,now,engaged=()=>false,
    pending=inputPending,idle=scheduleIdle,cancelIdle=id=>globalThis.cancelIdleCallback?.(id),
    residencyBudget,onEvict=()=>{},onRelease=()=>{}}) {
  let dead=false, failed=false, ready=false, init=null, active=0, reserved=0;
  let wanted=[], visible=new Set(), downgrade=[], camera=null, cameraVersion=0, scheduled=false, held=false, idleId=null;
  // Versioned wasm exports opt in together. Old packaged hosts keep their
  // previous producer-order commit contract.
  const owns=new Set();
  const independent=manifest.chunks.every(c=>(c.buildings ?? []).every(b=>{
    if(owns.has(b))return false;
    owns.add(b);return true;
  }));
  const pool=independent && typeof viewer.stream_targets==='function'
    && typeof viewer.evict_detail==='function' && typeof viewer.cancel_detail==='function'
    ? residencyPool(residencyBudget) : null;
  const suppressed=new Set();
  const requested=new Set(), waiting=new Set(), leases=new Map(), received=[], deadline=frameClock();
  function stopIdle(){ if(idleId!==null)cancelIdle(idleId); idleId=null; }
  function fail(error) {
    if (dead || failed) return;
    failed=true; stopIdle(); channel?.dispose(); received.length=0; onError(String(error));
  }
  function releaseWire(id){
    const run=leases.get(id);
    leases.delete(id);
    // Wire sections share one transferable backing store. Retire the whole
    // reservation only after its last member is committed or discarded.
    if(--run.left===0) reserved-=run.size;
  }
  function blocked(){
    const value=engaged() || pending();
    if(ready && value!==held){held=value;channel.hold?.(value);}
    return value;
  }
  // Release marks the point at which this tile may legitimately use the wire again.
  function releaseRequest(id){requested.delete(id);onRelease(id);}
  channel?.subscribe(t => {
    if (!waiting.delete(t.id)) return fail('Unexpected or repeated prepared detail');
    received.push({...t,kind:0,offset:0,begun:false});
  },fail,ids=>{
    for(const id of ids){
      if(!waiting.delete(id))return fail('Unexpected skipped detail');
      releaseRequest(id); releaseWire(id);
    }
    scheduled=false;plan();
  });
  function plan(){
    if (dead || failed || !ready || scheduled || active>=4 || reserved>=PREFETCH) return;
    const open=new Set(wanted.filter(id=>!requested.has(id)&&!suppressed.has(id)));
    for(const first of wanted){
      if(active>=4 || reserved>=PREFETCH) break;
      if(!open.has(first)) continue;
      // Reserve before fetching. Even a long camera sweep cannot stage an unbounded backlog.
      let lo=first,hi=first,size=manifest.chunks[first].length;
      const limit=Math.min(MAX_WIRE,PREFETCH-reserved);
      if (size>limit && reserved) continue;
      while(hi-lo+1<MAX_RUN && open.has(lo-1) && size+manifest.chunks[lo-1].length<=limit) size+=manifest.chunks[--lo].length;
      while(hi-lo+1<MAX_RUN && open.has(hi+1) && size+manifest.chunks[hi+1].length<=limit) size+=manifest.chunks[++hi].length;
      const ids=[];for(let i=lo;i<=hi;i++){open.delete(i);requested.add(i);ids.push(i);}
      active++;reserved+=size;
      const fromCameraVersion=cameraVersion;
      reader.wireRun(ids.map(id=>manifest.chunks[id])).then(bytes=>{
        if(dead || failed)return;
        if (!ids.some(id=>visible.has(id))) {
          // Camera moved while the wire request was in flight. Release the
          // reservation; a future visit may request this run again.
          globalThis.performance?.mark?.('twinview:detail-obsolete',{
            detail:{ids,fromCameraVersion,toCameraVersion:cameraVersion},
          });
          for (const id of ids) releaseRequest(id);
          reserved-=size; scheduled=false; return;
        }
        const run={size,left:ids.length};
        for (const id of ids) {waiting.add(id);leases.set(id,run);}
        channel.run(ids,bytes);
      }).catch(fail).finally(()=>{active--;plan();});
    }
    scheduled=open.size===0;
  }
  function request(cam){
    if(dead || failed)return;
    if(camera!==cam){
      camera=cam;cameraVersion++;
      const next=[...(pool?viewer.stream_targets(cam):viewer.needed(cam))];
      if(next.length!==wanted.length || next.some((id,i)=>id!==wanted[i])){
        wanted=next; visible=new Set(wanted); scheduled=false;
        pool?.view(wanted); suppressed.clear();
        if(ready)channel.view?.(wanted);
      }
      if(pool && typeof viewer.stream_lod_drop==='function')
        downgrade=[...viewer.stream_lod_drop(cam)].filter(id=>pool.has(id)&&!visible.has(id));
    }
    if(!wanted.length)return;
    init ??= reader.wireRun([manifest.palette]).then(async bytes=>{
      if (dead || failed) return;
      await channel.palette(bytes);
      ready=true; blocked(); channel.view?.(wanted); plan();
    }).catch(fail);
    plan();
  }
  // One call is one allocation, write or commit. Recheck the deadline and
  // input before all three, including between a slow allocation and its write.
  function evict(id){
    viewer.evict_detail(id);pool.evict(id);releaseRequest(id);
    if(visible.has(id))suppressed.add(id);
    onEvict(id);
  }
  function pendingWork(){return received.length || downgrade.length;}
  function step(quantum){
    const t=received[0];
    // A known-error tile can select the coarse LOD even with spare memory.
    // Unknown/offscreen tiles do not enter this list. Never mutate bindings
    // during a partial upload.
    if(downgrade.length&&!t?.begun){
      const id=downgrade.shift();
      if(pool.has(id)){
        evict(id);
        // Unlike a replacement eviction, this releases capacity without
        // consuming it. Reconsider tiles rejected under the old capacity.
        suppressed.clear();scheduled=false;plan();
      }
      return 0;
    }
    if(pool&&!visible.has(t.id)){
      if(t.begun)viewer.cancel_detail();
      received.shift();releaseRequest(t.id);releaseWire(t.id);channel.ack(t.id);plan();return 0;
    }
    if(!t.begun){
      if(pool){
        t.cost ??= preparedCost(t.fields);
        const next=pool.plan(t.id,t.cost);
        if(next===null){
          // With this ranking, a coarse fallback is the best possible state.
          // Do not repeatedly fetch the same unaffordable tile.
          pool.reject();suppressed.add(t.id);releaseRequest(t.id);
          received.shift();releaseWire(t.id);channel.ack(t.id);plan();return 0;
        }
        if(next.length){
          evict(next[0]);return 0;
        }
      }
      viewer.begin_detail(t.id,t.header);t.begun=true;return 0;
    }
    while(t.kind<t.fields.length && t.offset===t.fields[t.kind].length){t.kind++;t.offset=0;}
    if(t.kind===t.fields.length){
      // Baking advances the roof/picking state. Never drop or reorder a packet
      // after that boundary, even if the camera has since moved.
      viewer.finish_detail();pool?.put(t.id,t.cost);received.shift();releaseWire(t.id);
      onInstall(t.id);channel.ack(t.id);plan();return 0;
    }
    const bytes=t.fields[t.kind],stride=t.strides[t.kind];
    const n=Math.min(bytes.length-t.offset,Math.max(1,Math.floor(quantum/stride))*stride);
    viewer.write_detail(t.kind,t.offset,bytes.subarray(t.offset,t.offset+n));t.offset+=n;return n;
  }
  function drain(frameTime=now(),hardDeadline=Infinity){
    if(dead || failed)return;
    try {
      const end=Math.min(deadline(frameTime),hardDeadline);
      if(blocked())return;
      let bytes=0;
      while(pendingWork() && bytes<PREFETCH && now()<end){
        if(blocked())return;
        bytes+=step(UPLOAD_SLICE);
      }
      // On a device whose draw consumes the whole frame, use a genuine idle
      // turn for one small operation, never a forced timeout during input.
      if(pendingWork() && idle && idleId===null)idleId=idle(slot=>{
        idleId=null;
        try {
          if(!dead && !failed && pendingWork() && !blocked() && slot.timeRemaining()>1)step(16*1024);
        } catch(error){fail(error);}
      });
    } catch(error){fail(error);}
  }
  function residency(){
    if(!pool)return null;
    const staged=received[0]?.begun?received[0].cost:null;
    return {...pool.stats(),wireReservedBytes:reserved,inflightRequests:active,
      preparedPackets:received.length,
      preparedTransferBytes:received.reduce((total,p)=>p.fields.reduce((n,b)=>n+b.byteLength,total),0),
      stagingCpuBytes:staged?.cpuBytes??0,stagingGpuBytes:staged?.gpuBytes??0};
  }
  return {request,drain,residency,dispose(){dead=true;stopIdle();channel?.dispose();received.length=0;}};

}
