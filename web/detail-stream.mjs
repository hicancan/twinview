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
    subscribe(item,error) { listener = {item,error}; if (terminal) error(terminal); },
    dispose() { stop(Error('Geometry Worker disposed'),false); },
  };
}

// A held gesture owns the main thread. Uploads wait, and with them the acks the
// Worker needs before baking further, so under a shared CPU budget nothing
// competes with input; streaming resumes when the hand lets go.
const inputPending = () => globalThis.navigator?.scheduling?.isInputPending?.() ?? false;
export function detailStream({viewer,reader,manifest,channel,onInstall,onError,now,engaged=()=>false}) {
  let dead=false, failed=false, ready=false, init=null, active=0, reserved=0;
  let wanted=[], visible=new Set(), camera=null, cameraVersion=0, scheduled=false;
  const requested=new Set(), waiting=new Set(), received=[];
  function fail(error) {
    if (dead || failed) return;
    failed=true; channel?.dispose(); received.length=0; onError(String(error));
  }
  channel?.subscribe(t => {
    if (!waiting.delete(t.id)) return fail('Unexpected or repeated prepared detail');
    received.push({...t,kind:0,offset:0,begun:false});
  },fail);
  function plan(){
    if (dead || failed || !ready || scheduled || active>=4 || reserved>=PREFETCH) return;
    const open=new Set(wanted.filter(id=>!requested.has(id)));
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
          for (const id of ids) requested.delete(id);
          reserved-=size; scheduled=false; return;
        }
        for (const id of ids) waiting.add(id);
        channel.run(ids,bytes);
      }).catch(fail).finally(()=>{active--;plan();});
    }
    scheduled=open.size===0;
  }
  function request(cam){
    if(dead || failed)return;
    if(camera!==cam){camera=cam;cameraVersion++;wanted=[...viewer.needed(cam)];visible=new Set(wanted);scheduled=false;}
    if(!wanted.length)return;
    init ??= reader.wireRun([manifest.palette]).then(async bytes=>{
      if (dead || failed) return;
      await channel.palette(bytes);
      ready=true; plan();
    }).catch(fail);
    plan();
  }
  function upload(){
    if(dead || failed || engaged())return;
    const start=now();let work=0;
    while(received.length && work<4*1024*1024 && now()-start<4 && !inputPending()){
      const t=received[0];
      // Once baked the producer has advanced its roof/metadata caches. Always
      // commit these packets in order, even if the camera has just moved.
      if(!t.begun){viewer.begin_detail(t.id,t.header);t.begun=true;}
      while(t.kind<t.fields.length && t.offset===t.fields[t.kind].length){t.kind++;t.offset=0;}
      if(t.kind===t.fields.length){
        viewer.finish_detail();received.shift();reserved-=manifest.chunks[t.id].length;
        onInstall(t.id);channel.ack(t.id);plan();continue;
      }
      const bytes=t.fields[t.kind],n=sliceLength(bytes.length-t.offset,t.strides[t.kind]);
      viewer.write_detail(t.kind,t.offset,bytes.subarray(t.offset,t.offset+n));t.offset+=n;work+=n;
    }
  }
  function drain(){ try { upload(); } catch (error) { fail(error); } }
  return {request,drain,dispose(){dead=true;channel?.dispose();received.length=0;}};
}
