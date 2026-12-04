import mode from './pkg/mode.js';
import {packReader} from './pack.mjs';
import {openRenderer} from './loader.mjs';
import {createRuntime} from './runtime.mjs';
import {bindCameraInput} from './camera-input.mjs';

const raf = () => new Promise(resolve => requestAnimationFrame(resolve));
const inUse = new WeakSet();
const requestModule = name => name === 'dual'
  ? import('./pkg/dual/twinview.js') : import('./pkg/webgpu-only/twinview.js');
function sizeFor(canvas) {
  const rect = canvas.getBoundingClientRect();
  const cssW = Math.max(1,rect.width), cssH = Math.max(1,rect.height);
  const ratio = Math.min(window.devicePixelRatio || 1,1.5,8192/Math.max(cssW,cssH));
  return {cssW,cssH,pxW:Math.max(1,Math.round(cssW*ratio)),pxH:Math.max(1,Math.round(cssH*ratio))};
}

/** Mount a reusable campus map. Disable built-in input for externally driven views. */
export async function attach(canvas, {manifestUrl,packUrl,transparentSky = false,interactive = true,
  camera,cameraLimits,walkWorld,spawn,adaptiveResolution = true} = {}) {
  if (!canvas?.ownerDocument || canvas.tagName !== 'CANVAS') throw new TypeError('expected an HTMLCanvasElement');
  if (inUse.has(canvas)) throw Error('This canvas already has a twinview renderer');
  if (!manifestUrl || !packUrl) throw new TypeError('manifestUrl and packUrl are required');
  if (typeof transparentSky !== 'boolean') throw new TypeError('transparentSky must be a boolean');
  if (typeof interactive !== 'boolean') throw new TypeError('interactive must be a boolean');
  if (typeof adaptiveResolution !== 'boolean') throw new TypeError('adaptiveResolution must be a boolean');
  if (spawn !== undefined && walkWorld == null) throw new TypeError('spawn needs an authored walkWorld');
  if (location.protocol === 'file:') throw Error('Use HTTPS or localhost, not a local index.html file');
  const epoch = performance.now(), abort = new AbortController();
  const transport = {bytes:0,requests:0,mode:null};
  const get = (url,options) => fetch(url,{...options,signal:abort.signal});
  inUse.add(canvas);
  const scene = (async () => {
    const response = await get(manifestUrl);
    if (!response.ok) throw Error(`Manifest HTTP ${response.status}`);
    const raw = await response.text(), manifest = JSON.parse(raw);
    transport.bytes += new TextEncoder().encode(raw).length;
    const reader = packReader(packUrl,manifest,{fetcher:get,onBody: entry => {
      transport.bytes += entry.bytes;
      transport.requests++;
      transport.mode = entry.mode;
    }});
    return {raw,manifest,reader,eagerWire:await reader.wireRun([manifest.eager])};
  })();
  scene.catch(()=>{});
  let viewer, active, channel;
  try {
    const result = await openRenderer({
      mode,hasGpu:!!(isSecureContext && navigator.gpu),load:requestModule,scene,canvas,transparentSky,
      signal:abort.signal,
      surface:(visible,gl)=>{
        const {pxW,pxH}=sizeFor(visible);
        visible.width=pxW;visible.height=pxH;
        if (gl) {
          if (transparentSky && !visible.getContext('webgl2',{alpha:true,premultipliedAlpha:true})
              ?.getContextAttributes()?.alpha) throw Error('WebGL 2 needs an alpha-enabled canvas for transparent sky');
          return visible;
        }
        // A failed adapter/device must not lock the caller's canvas to WebGPU.
        const scratch=visible.ownerDocument.createElement('canvas');
        scratch.width=pxW; scratch.height=pxH;
        return scratch;
      },
      promote:(v,visible,gl)=>{if(!gl)v.bind_canvas(visible);},
    });
    ({viewer,channel}=result);
    const {variant}=result, backend=result.gl?'WebGL2':'WebGPU';
    const {manifest,reader}=await scene;
    let measured = sizeFor(canvas);
    const onResize = () => { measured = sizeFor(canvas); };
    const observer = new ResizeObserver(onResize);
    observer.observe(canvas);
    window.addEventListener('resize',onResize);
    const detach = () => {
      observer.disconnect();
      window.removeEventListener('resize',onResize);
      abort.abort();
      inUse.delete(canvas);
    };
    active = createRuntime({canvas,viewer,manifest,reader,transport,variant,backend,adapter:viewer.adapter(),
      channel,
      camera,cameraLimits,adaptiveResolution,bindInput:handlers=>bindCameraInput(canvas,viewer.input_recognizer(),handlers,
        {interactive,report:e=>window.reportError ? window.reportError(e) : console.error(e)}),
      env:{epoch,size:()=>measured,measure:onResize,now:()=>performance.now(),
        reducedMotion:()=>window.matchMedia('(prefers-reduced-motion: reduce)').matches,
        raf:requestAnimationFrame.bind(window),
        cancel:cancelAnimationFrame.bind(window),abort:detach,hidden:()=>document.hidden,
        visibility: listener => {
          document.addEventListener('visibilitychange',listener);
          return () => document.removeEventListener('visibilitychange',listener);
        },
        report:e=>window.reportError ? window.reportError(e) : console.error(e)}});
    if (walkWorld !== undefined) active.api.setWalkWorld(walkWorld);
    if (spawn !== undefined && !active.api.spawnAt(spawn)) {
      throw Error('Spawn lacks a verified dry or authored floor stance');
    }
    active.initial();
    const context = canvas.getContext(backend === 'WebGPU' ? 'webgpu' : 'webgl2');
    const queue = backend === 'WebGPU' && context?.getConfiguration?.()?.device?.queue;
    // Eager reaches a renderer presentation boundary before scheduling any palette or chunk.
    if (queue?.onSubmittedWorkDone) await queue.onSubmittedWorkDone();
    else if (backend === 'WebGL2') context?.finish();
    await raf(); await raf();
    active.start(performance.now()-epoch);
    return active.api;
  } catch (error) {
    if (active) active.dispose(); else { channel?.dispose(); viewer?.free?.(); abort.abort(); inUse.delete(canvas); }
    throw error;
  }
}
