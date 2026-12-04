import {geometryChannel,openBakeWorker,sliceLength} from './detail-stream.mjs';

const yieldTask = () => globalThis.scheduler?.yield?.() ?? new Promise(r=>setTimeout(r,0));

// Copy transferable fields into a receiver, without decoding or re-baking the scene.
// Measured task budgets yield to input even when a field spans many megabytes.
export async function eagerReceiver(wasm,raw,packet,{now=()=>performance.now(),yieldTurn=yieldTask,signal}={}) {
  signal?.throwIfAborted();
  const receiver = new wasm.EagerReceiver(raw,packet.header);
  try {
    let start=now();
    for (const [kind,bytes] of packet.fields.entries()) {
      const stride=packet.strides[kind];
      for (let offset=0;offset<bytes.length;) {
        const n=sliceLength(bytes.length-offset,stride);
        receiver.write(kind,offset,bytes.subarray(offset,offset+n)); offset+=n;
        if (now()-start>=4) { await yieldTurn(); signal?.throwIfAborted(); start=now(); }
      }
    }
    return receiver;
  } catch (error) { receiver.free(); throw error; }
}

/**
 * The public renderer and the measurement harness share this path. A device
 * refusal changes the rendering bundle, not the scene. Both bundles consume
 * the same backend-neutral packet and detail stream.
 */
export async function openRenderer({
  mode='auto', force, hasGpu, load, scene, canvas, replace=c=>c, note=()=>{},
  surface=c=>c, promote=()=>{}, transparentSky=false, workerFactory=openBakeWorker, signal,
}) {
  const small=mode==='dual'?'dual':'webgpu-only', allowGl=mode!=='webgpu-only' && force!=='webgpu';
  if (force==='gl' && !allowGl) throw Error('WebGL 2 is not in this distribution.');
  if (!hasGpu && !allowGl) throw Error('WebGPU unavailable on this device or origin.');

  const modules=new Map();
  const getModule=variant=>{
    if (!modules.has(variant)) modules.set(variant,(async()=>{
      const m=await load(variant); await m.default(); return m;
    })());
    return modules.get(variant);
  };
  let channel, packet, prepared, raw, viewer, decodeScene;
  function abort(){channel?.dispose();}
  signal?.throwIfAborted(); signal?.addEventListener('abort',abort,{once:true});
  async function attempt(variant,gl) {
    // Overlap worker script loading, wasm loading and the eager range. Wait for
    // binding before transfer, so an unloadable module can't detach the only
    // copy of the input before fallback gets a chance.
    const bundle=getModule(variant);
    bundle.catch(()=>{});
    let bound;
    if (!channel) {
      channel=geometryChannel(workerFactory(variant));
      const thisChannel=channel;
      bound=bundle.then(m=>thisChannel.bind(m.compiledModule()));
    }
    let abandoned=false, device, held;
    // Adapter/device and pipeline startup is independent of scene data. Acquire
    // the scratch surface while the pack is in flight and the Worker is baking.
    // Observing the rejection here prevents an early device failure from racing
    // past scene validation (or leaving an unhandled rejection).
    const startup=bundle.then(async wasm=>{
      if (abandoned) return;
      const target=surface(canvas,gl);
      if (wasm.Viewer.prepare_device) {
        const d=await wasm.Viewer.prepare_device(target,gl,transparentSky);
        if (abandoned) d.free(); else device=d;
      }
      return target;
    });
    startup.catch(()=>{});
    try {
      const [wasm,source]=await Promise.all([bundle,scene,bound]);
      signal?.throwIfAborted();
      if (!packet) {
        raw=source.raw;
        decodeScene=channel.eager(raw,source.eagerWire);
        packet=await decodeScene;
      }
      prepared=eagerReceiver(wasm,raw,packet,{signal});
      held=await prepared;
      const target=await startup;
      signal?.throwIfAborted();
      const receiver=held; held=null;
      if (device) {
        const d=device; device=null;
        viewer=await d.finish(receiver); // consumes the device and receiver
      } else {
        viewer=await wasm.Viewer.create_prepared(target,receiver,gl,transparentSky);
      }
      signal?.throwIfAborted();
      promote(viewer,canvas,gl);
      return {viewer,variant,gl,orbit:wasm.orbit_camera,channel,workerResources:packet.resources ?? []};
    } finally {
      abandoned=true; held?.free(); device?.free();
    }
  }
  try {
    if (hasGpu && force!=='gl') {
      try {return await attempt(small,false);}
      catch(error) {
        // Data/validation failures are terminal. Only backend startup may fall back.
        await scene; await decodeScene; await prepared;
        signal?.throwIfAborted();
        viewer?.free?.(); viewer=null;
        if(!allowGl) throw error;
        if(!packet){channel?.dispose();channel=null;}
        note(String(error));canvas=replace(canvas);
      }
    }
    return await attempt('dual',true);
  } catch (error) { viewer?.free?.();channel?.dispose();throw error; }
  finally {signal?.removeEventListener('abort',abort);}
}
