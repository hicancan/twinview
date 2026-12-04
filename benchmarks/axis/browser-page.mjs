// Run the production loader, frame loop and detail producer with one explicit
// camera pose per rAF. Benchmark-only errors are surfaced outside the canvas.
import mode from '/pkg/mode.js';
import { openRenderer } from '/loader.mjs';
import { packReader } from '/pack.mjs';
import { createRuntime } from '/runtime.mjs';

const config = new URLSearchParams(location.search);
const purpose = config.get('pass');
const key = config.get('landmark');
const adaptiveResolution = config.get('adaptive') !== 'off';
const time = '2026-06-21T12:00:00+08:00';
const raf = window.requestAnimationFrame.bind(window);
const next = () => new Promise(resolve => raf(resolve));
const abort = new AbortController();
let active, clock, pending, latest, current;
const record = {done:false, error:null, frames:[], fallbacks:[]};
window.axis = record;

async function main() {
  const poses = await (await fetch('/axis-poses.json')).json();
  if (poses.format !== 'twinview-axis-poses/1') throw Error('unexpected pose format');
  const samples = poses.frames;
  const first = key ? samples.find(f => f.landmark === key) : samples[0];
  if (!first) throw Error('missing camera sample ' + key);
  current = JSON.stringify(first.pose);
  const {width, height} = first.pose;
  const size = {cssW:width,cssH:height,pxW:width,pxH:height};
  const canvas = document.querySelector('canvas');
  canvas.width=width; canvas.height=height;
  const transport = {bytes:0,requests:0,mode:null};
  const epoch = performance.now();
  const scene = (async()=>{
    const response = await fetch('/data/manifest.json',{signal:abort.signal});
    if (!response.ok) throw Error('manifest ' + response.status);
    const raw=await response.text(), manifest=JSON.parse(raw);
    transport.bytes += new TextEncoder().encode(raw).length;
    const reader=packReader('/data/'+manifest.pack,manifest,{requireRange:true,
      fetcher:(url, opt)=>fetch(url,{...opt,signal:abort.signal}),
      onBody:entry=>{transport.mode=entry.mode;transport.requests++;transport.bytes+=entry.bytes;}});
    return {raw,manifest,reader,eagerWire:await reader.wireRun([manifest.eager])};
  })();
  scene.catch(()=>{});
  const {viewer, variant, gl, channel, workerResources}=await openRenderer({
    mode,hasGpu:!!(isSecureContext && navigator.gpu),force:config.get('backend') || undefined,
    load:variant=>import('/pkg/'+variant+'/twinview.js'),scene,canvas,signal:abort.signal,
    note:s=>record.fallbacks.push(s),
    surface:(visible,isGl)=>{
      if (isGl) return visible;
      const c=document.createElement('canvas');
      c.width=width;c.height=height;
      return c;
    },
    promote:(v, visible, isGl)=>{if(!isGl)v.bind_canvas(visible);},
  });
  const {manifest,reader}=await scene;
  const backend=gl?'WebGL2':'WebGPU';
  Object.assign(record,{backend,adapter:viewer.adapter(),variant,workerResources,rasterAdaptiveRequested:adaptiveResolution});
  const context=canvas.getContext(gl?'webgl2':'webgpu');
  const device=!gl && context?.getConfiguration?.()?.device;
  const fence=async()=>{
    if(device?.queue.onSubmittedWorkDone)await device.queue.onSubmittedWorkDone();
    else if(gl && context?.finish)context.finish();
    await next();
    await next();
  };
  let index=0;
  const fail=e=>{record.error=String(e?.stack||e); active?.dispose();};
  const timed = cb => raf(t=>{
    if (record.error || record.done) return;
    try {
      const f=samples[index];
      current=JSON.stringify(f.pose);
      const t0=performance.now();
      cb(t);
      if (!latest || latest.error) throw Error(latest?.error || 'no frame stats');
      const cpu=performance.now()-t0;
      record.frames.push({
        index: f.index, simulation_s:f.simulation_s, phase:f.phase, landmark:f.landmark,
        frame_ms:clock == null ? null : t-clock, render_and_stream_cpu_ms:cpu,
        render_size:latest.renderSize, render_target_bytes:latest.renderTargetBytes ?? null,
        chunks_loaded:latest.chunksLoaded, scene_wire_bytes:transport.bytes,
        residency:latest.detailResidency ?? null,
      });
      clock=t;
      index++;
      if(index===samples.length){
        record.done=true;
        record.scene_wire_bytes_read=transport.bytes;
        record.pack_requests=transport.requests;
        active.dispose();
      }
    } catch(e) {fail(e);}
  });
  active=createRuntime({canvas,viewer,manifest,reader,transport,variant,backend,adapter:record.adapter,
    channel,adaptiveResolution,env:{epoch,size:()=>size,now:()=>performance.now(),abort:()=>abort.abort(),
      hidden:()=>document.hidden,report:fail,replayCamera:()=>current,replayTimeSeconds:0,
      raf:purpose==='timing' ? timed : cb => (pending=cb,1),
      cancel:purpose==='timing' ? window.cancelAnimationFrame.bind(window) : ()=>{pending=null;}}});
  active.api.setTime(new Date(time));
  active.initial();
  await fence();
  active.api.onFrame(s=>{latest=s;});
  const start = () => active.start(performance.now()-epoch);
  if (purpose === 'timing') {
    start();
    return;
  }
  if (purpose !== 'visuals') throw Error('invalid replay pass');
  record.ready=true;
  let started=false;
  record.step=async(steps=1)=>{
    if (!started) {start();started=true;}
    for(let i=0; i<steps; i++){
      await next();
      if(!pending)throw Error('no scheduled frame');
      const frame=pending; pending=null;
      frame(performance.now());
      if(latest?.error || record.error)throw Error(latest?.error || record.error);
    }
    await fence();
    return {bytes:transport.bytes,chunks:latest?.chunksLoaded,residency:latest?.detailResidency};
  };
}
main().catch(e=>{record.error=String(e?.stack||e);active?.dispose();});
