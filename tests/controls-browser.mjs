// Serial desktop Chrome checks of the published SDK; all fixture geometry is synthetic.
import assert from 'node:assert/strict';
import {spawn,spawnSync} from 'node:child_process';
import {once} from 'node:events';
import {mkdtemp,readFile,mkdir,rm,writeFile} from 'node:fs/promises';
import http from 'node:http';
import {tmpdir} from 'node:os';
import path from 'node:path';
import {fixture,physicalOrigin} from './controls-fixture.mjs';
import {shiftCenter} from '../web/camera.mjs';

const [chrome,sdk,out,campusDir] = process.argv.slice(2);
if (!out) throw Error('Usage: node tests/controls-browser.mjs CHROME SDK OUT');
await mkdir(out,{recursive:true});
const sample = fixture(), root = path.resolve(sdk);
const campus = campusDir ? {
  manifest:JSON.parse(await readFile(path.join(campusDir,'manifest.json'),'utf8')),
  pack:await readFile(path.join(campusDir,'twin.pack')),
} : null;
const scale = Number(process.env.TWIN_TEST_DPR || 1);
const sleep = ms=>new Promise(resolve=>setTimeout(resolve,ms));
const mime = {'.js':'text/javascript','.mjs':'text/javascript','.wasm':'application/wasm'};
const page=Buffer.from('<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1"><style>body{margin:0;background:#ff00b2}canvas{position:fixed;inset:0;width:100%;height:100%}</style><canvas></canvas>');
const requests = new Map();
const server = http.createServer(async(req,res)=>{
  const name = new URL(req.url,'http://localhost').pathname;
  requests.set(name,(requests.get(name)??0)+1);
  try {
    if (name==='/') { res.writeHead(200,{'Content-Type':'text/html'}).end(page);return; }
    const official=name.startsWith('/campus/'), scene=official?campus:sample;
    if (scene && name.endsWith('/manifest.json')) {
      res.writeHead(200,{'Content-Type':'application/json'}).end(JSON.stringify(scene.manifest));return;
    }
    if (scene && name.endsWith('/twin.pack')) {
      const match = /^bytes=(\d+)-(\d+)$/.exec(req.headers.range || '');
      if (!match) {res.writeHead(416).end();return;}
      const a=+match[1], b=+match[2];
      res.writeHead(206,{'Content-Type':'application/octet-stream','Content-Range':`bytes ${a}-${b}/${scene.pack.length}`}).end(scene.pack.subarray(a,b+1));
      return;
    }
    const local=path.resolve(root,'.'+name);
    if (!local.startsWith(root+path.sep)) {res.writeHead(404).end();return;}
    res.writeHead(200,{'Content-Type':mime[path.extname(name)]||'application/octet-stream'}).end(await readFile(local));
  } catch(e) { if (!res.headersSent) res.writeHead(404);res.end(); }
});
server.listen(0,'127.0.0.1');
await once(server,'listening');
try {
  for (const backend of process.env.TWIN_TEST_BACKENDS?.split(',') ?? ['WebGPU','WebGL2']) await probe(backend,`http://127.0.0.1:${server.address().port}/`);
} finally {server.closeAllConnections();await new Promise(resolve=>server.close(resolve));}

async function probe(backend,url) {
  requests.clear();
  const profile=await mkdtemp(path.join(tmpdir(),'campus-controls-'));
  const processChrome=spawn(path.resolve(chrome),['--headless=new','--user-data-dir='+profile,'--remote-debugging-port=0',
    '--remote-debugging-address=127.0.0.1','--disable-extensions','--no-first-run','--disable-background-networking',
    '--no-sandbox','--window-size=920,650','about:blank'],{stdio:'ignore'});
  let websocket;
  const exceptions=[], performanceWarnings=[];
  try {
    let port;
    for (let i=0;i<130&&!port;i++) {
      try {port=(await readFile(path.join(profile,'DevToolsActivePort'),'utf8')).split(/\r?\n/)[0];}
      catch {await sleep(100);}
    }
    assert.ok(port,'Chrome debug port unavailable');
    const debug='http://127.0.0.1:'+port;
    const tab=(await (await fetch(debug+'/json/list')).json()).find(p=>p.type==='page');
    const version=(await (await fetch(debug+'/json/version')).json()).Browser;
    websocket=new WebSocket(tab.webSocketDebuggerUrl);
    await new Promise((resolve,reject)=>{websocket.onopen=resolve;websocket.onerror=reject;});
    let seq=0;const tasks=new Map();
    const cdp=(method,params={})=>new Promise((resolve,reject)=>{
      tasks.set(++seq,{resolve,reject});websocket.send(JSON.stringify({id:seq,method,params}));
    });
    websocket.onmessage=event=>{
      const m=JSON.parse(event.data);
      const p=tasks.get(m.id);
      if (p) {tasks.delete(m.id);if(m.error)p.reject(Error(m.error.message));else p.resolve(m.result);}
      if (m.method==='Runtime.exceptionThrown') exceptions.push(m.params.exceptionDetails.exception?.description);
      if (m.method==='Log.entryAdded'&&['warning','error'].includes(m.params.entry.level)
          && m.params.entry.source!=='network'
          && !m.params.entry.text.includes('powerPreference option is currently ignored')) {
        const message=m.params.entry.text;
        if (backend==='WebGL2' && message.includes('This discarded the shadow copy that was created to accelerate readback.')) {
          performanceWarnings.push(message);
        } else exceptions.push(message);
      }
      if (m.method==='Runtime.consoleAPICalled' && ['warning','warn','error'].includes(m.params.type))
        exceptions.push(m.params.args.map(x=>x.value||x.description).join(' '));
    };
    const evalJs=async expression=>{
      const r=await cdp('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});
      if (r.exceptionDetails) throw Error(r.exceptionDetails.exception?.description||r.exceptionDetails.text);
      return r.result.value;
    };
    await cdp('Page.enable');await cdp('Runtime.enable');await cdp('Log.enable');
    await cdp('Emulation.setDeviceMetricsOverride',{width:820,height:540,deviceScaleFactor:scale,mobile:false});
    if (backend==='WebGL2') await cdp('Page.addScriptToEvaluateOnNewDocument',{
      source:"Object.defineProperty(navigator,'gpu',{value:undefined})",
    });
    await cdp('Page.navigate',{url});
    await sleep(650);
    const coords=Object.fromEntries([['room',[-12,-.061,12.5]],['roof',[-12,6,20]],
      ['flat',[-12,6,6.24]],['context',[31,7,20]],['contextFlat',[31,7,6.24]],
      ['tree',[-31,8,17]],['turf',[7,-12,4]],['pond',[0,-20,4.055]]]
      .map(([k,[e,n,h]])=>[k,[...shiftCenter(physicalOrigin,e,n),h]]));
    await evalJs(`(async()=>{
      const {attach}=await import('/twinview.js');
      window.points=${JSON.stringify(coords)};
      window.view={center:${JSON.stringify(physicalOrigin)},zoom:19.4,bearing:0,pitch:56};
      window.waitDraw=async (n=4)=>{
        for(let i=0;i<n;i++)await new Promise(requestAnimationFrame);
        return window.stats;
      };
      window.start=async (transparent,official=false)=>{
        window.r?.dispose();
        const original=document.querySelector('canvas');
        const c=original.cloneNode(); original.replaceWith(c);
        const dir=official?'/campus':'';
        window.r=await attach(c,{manifestUrl:dir+'/manifest.json',packUrl:dir+'/twin.pack',transparentSky:transparent});
        if(document.querySelector('canvas')!==c)throw Error('caller canvas was replaced');
        r.setCamera(official?{...r.getCamera(),zoom:18.1,pitch:55}:view);r.setTime(new Date('2026-06-21T12:00:00+08:00'));
        r.onFrame(s=>window.stats=s);
        for(let i=0;i<90&&(!window.stats.chunksLoaded);i++)await waitDraw(2);
        return window.stats;
      };
      window.hit=name=>{const p=r.project(points[name]);return p?r.pick(p.x,p.y):null;};
      return await start(false);
    })()`);
    assert.equal(await evalJs('stats.backend'),backend);
    assert.equal(await evalJs('stats.chunksLoaded'),1);
    assert.deepEqual(await evalJs("hit('room')"),{building:'test/A',room:'test/A-101'});
    assert.deepEqual(await evalJs("hit('roof')"),{building:'test/A',room:null});
    assert.deepEqual(await evalJs("hit('context')"),{building:null,room:null});
    const capture=async (name,samplePixels=true)=>{
      const img=await cdp('Page.captureScreenshot',{format:'png'});
      await writeFile(path.join(out,`${backend}-${name}.png`),Buffer.from(img.data,'base64'));
      if (!samplePixels) return;
      return evalJs(`(async()=>{
        const decoded=await createImageBitmap(await(await fetch('data:image/png;base64,${img.data}')).blob());
        const c=new OffscreenCanvas(decoded.width,decoded.height),g=c.getContext('2d',{willReadFrequently:true});
        g.drawImage(decoded,0,0);
        const sx=c.width/document.documentElement.clientWidth, sy=c.height/document.documentElement.clientHeight;
        const sample=(x,y)=>Array.from(g.getImageData(Math.round(x*sx),Math.round(y*sy),1,1).data.slice(0,3));
        const coordinates=Object.fromEntries(Object.entries(points).map(([id,q])=>[id,r.project(q)]));
        return {corner:sample(15,15), ...Object.fromEntries(Object.entries(coordinates).flatMap(([id,p])=>p&&
          p.x>0&&p.x*sx<c.width-1&&p.y>0&&p.y*sy<c.height-1?[[id,sample(p.x,p.y)]]:[]))};
      })()`);
    };
    const baseline=await capture('day');
    assert.ok(baseline.roof.some(n=>n>25),JSON.stringify({baseline,exceptions}));
    const visible=await evalJs(`(async()=>{
      const inside=[...points.roof.slice(0,2),12];
      const start=performance.now();
      const p=[points.room,inside,points.roof,points.turf,[0,0,0]];
      const queries=Array.from({length:3},()=>r.visible(Array.from({length:799},(_,i)=>p[i%p.length])));
      const result=await Promise.race([Promise.all(queries),new Promise((_,reject)=>setTimeout(()=>reject(Error('async depth batch timed out')),8000))]);
      return {result,ms:performance.now()-start};
    })()`);
    const expected=Array.from({length:799},(_,i)=>[true,false,true,true,false][i%5]);
    for (const result of visible.result) assert.deepEqual(result,expected);
    const revealed=await evalJs(`(async()=>{
      r.setHidden(['test/A']);await waitDraw(2);
      const visible=await r.visible([[...points.roof.slice(0,2),12]]);
      r.setHidden([]);await waitDraw(2);
      return visible[0];
    })()`);
    assert.equal(revealed,true,'the depth query must see through hidden buildings');
    await evalJs("(async()=>{r.setGrade('dark');r.setRoomStates(new Map([['test/A-101','lit']]));await waitDraw()})()");
    const dark=await capture('grade-dark-day');
    const sum=rgb=>rgb.reduce((a,b)=>a+b,0);
    assert.ok(sum(dark.roof)<sum(baseline.roof)-50);
    assert.ok(sum(dark.room)<sum(baseline.room)+10,'dark grade at noon must not switch on room lighting');
    await evalJs("(async()=>{r.setGrade('normal');await waitDraw()})()");
    const restored=await capture('grade-restored-day');
    assert.deepEqual(restored.roof,baseline.roof);
    await evalJs("(async()=>{r.setTime(new Date('2026-06-21T00:00:00+08:00'));await waitDraw()})()");
    const auto=await capture('normal-night-lit');
    await evalJs("(async()=>{r.setRoomStates(new Map());await waitDraw()})()");
    const unlit=await capture('normal-night-unlit');
    assert.ok(sum(auto.room)>sum(unlit.room)+100,'only the room state should switch on glazing');
    if (process.env.TWIN_TEST_FOCUS === 'f3') {
      const variant=backend==='WebGPU'?'webgpu-only':'dual';
    assert.ok(requests.has('/bake-'+variant+'.worker.mjs'),'incremental geometry must come from the selected Worker');
    assert.ok(!requests.has('/bake-'+(variant==='dual'?'webgpu-only':'dual')+'.worker.mjs'));
    assert.equal(requests.get('/pkg/'+variant+'/twinview_bg.wasm'),1,'main and Worker must share one compiled WASM');
    await evalJs('r.dispose()');
      assert.deepEqual(exceptions,[]);
      await writeFile(path.join(out,backend+'.json'),JSON.stringify({
        backend,version,devicePixelRatio:scale,baseline,dark,restored,auto,unlit,revealed,performanceWarnings,
        visibility:{ms:visible.ms,count:visible.result[0].length,coalesced:visible.result.length},
      },null,2));
      console.log(backend,'room state, grade and time, hidden geometry, 3×799 point depth query');
      return;
    }
    await evalJs("(async()=>{r.setTime(new Date('2026-06-21T12:00:00+08:00'));r.setFade(1);await waitDraw()})()");
    const faded=await capture('fade');
    assert.notDeepEqual(faded.roof,restored.roof);
    if (faded.turf&&restored.turf) assert.deepEqual(faded.turf,restored.turf);
    await evalJs('(async()=>{r.setFade(0);await waitDraw()})()');
    const flatten=await evalJs(`(async()=>{
      const start=performance.now();let frames=0;
      const before=stats.packRequests;
      for(;;){const ms=await new Promise(requestAnimationFrame);const t=Math.min((ms-start)/780,1);
        r.setFlatten(1-.86*t);frames++;if(t===1)break;}
      await waitDraw();
      return {frames,elapsed:performance.now()-start,old:hit('roof'),lower:hit('flat'),before,after:stats.packRequests};
    })()`);
    assert.ok(flatten.frames>3&&flatten.elapsed>=775);
    assert.notEqual(flatten.old?.building,'test/A');
    assert.equal(flatten.lower.building,'test/A');
    assert.equal(flatten.before,flatten.after);
    const flat=await capture('flatten-014');
    assert.ok(flat.context && flat.contextFlat);
    assert.ok(flat.context.reduce((n,v,i)=>n+Math.abs(v-restored.context[i]),0)>32,'tagged off-campus shell must flatten');
    assert.deepEqual(flat.tree,restored.tree,'untagged foliage must not flatten');
    await evalJs("(async()=>{r.setHidden(['test/A']);await waitDraw()})()");
    assert.notEqual(await evalJs("hit('flat')?.building"),'test/A');
    const hidden=await capture('hidden');
    await evalJs("(async()=>{r.setHidden([]);r.setFlatten(1);r.setFade(0);await waitDraw()})()");
    assert.equal(await evalJs("hit('room')?.room"),'test/A-101');
    await evalJs("(async()=>{r.setCamera({...view,pitch:82});await waitDraw()})()");
    const opaque=await capture('opaque-sky');
    assert.notDeepEqual(opaque.corner,[255,0,178]);
    await evalJs("(async()=>{await start(true);r.setCamera({...view,pitch:82});r.setGrade('normal');await waitDraw()})()");
    const transparent=await capture('transparent-sky');
    assert.deepEqual(transparent.corner,[255,0,178],'sky should expose the caller background');
    assert.ok(transparent.roof && transparent.roof.join(',')!=='255,0,178','building must remain opaque');
    assert.ok(transparent.pond,'water sample should be visible');
    assert.notDeepEqual(transparent.pond,[255,0,178],'water must remain opaque');
    if (campus) {
      const world=await evalJs('start(false,true)');
      assert.ok(world.chunksLoaded>0 && world.error===null);
      await capture('campus-100',false);
      await evalJs("(async()=>{r.setHidden(['仙林/教3']); r.setFlatten(.14); r.setFade(1); await waitDraw(8);})()");
      assert.equal(await evalJs('stats.error'),null);
      await capture('campus-hidden-014',false);
    }
    const variant=backend==='WebGPU'?'webgpu-only':'dual';
    assert.ok(requests.has('/bake-'+variant+'.worker.mjs'),'incremental geometry must come from the selected Worker');
    assert.ok(!requests.has('/bake-'+(variant==='dual'?'webgpu-only':'dual')+'.worker.mjs'));
    assert.equal(requests.get('/pkg/'+variant+'/twinview_bg.wasm'),1,'main and Worker must share one compiled WASM');
    await evalJs('r.dispose()');
    assert.deepEqual(exceptions,[]);
    await writeFile(path.join(out,backend+'.json'),JSON.stringify({backend,version,performanceWarnings,flatten,baseline,dark,restored,auto,unlit,visible: {ms:visible.ms,count:visible.result[0].length},faded,flat,hidden,opaque,transparent},null,2));
    console.log(backend,'batched depth, room hit/reset, grade independent of time, fade, nonzero base, transparent sky',flatten.frames,'frames');
  } catch (error) {
    if (exceptions.length) console.error(exceptions.join('\n').slice(0,5000));
    throw error;
  } finally {
    websocket?.close();
    if (processChrome.pid&&processChrome.exitCode===null) {
      if (process.platform==='win32') spawnSync('taskkill',['/PID',String(processChrome.pid),'/T','/F'],{stdio:'ignore'});
      else processChrome.kill();
    }
    await rm(profile,{recursive:true,force:true,maxRetries:4,retryDelay:200}).catch(()=>{});
  }
}
