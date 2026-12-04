// Opt-in real adapter acceptance. Reads compiled public artifacts only.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {mkdtemp, readFile, mkdir, rm, writeFile} from 'node:fs/promises';
import http from 'node:http';
import path from 'node:path';

const [chrome,sdk,twin,space,out,...requested] = process.argv.slice(2);
if (!out) throw Error('Usage: node tests/walk-browser.mjs CHROME SDK TWIN SPACE OUT [WebGL2 WebGPU]');
const backends=requested.length ? requested : ['WebGL2'];
const root=path.resolve(sdk);
const names=['manifest.json','twin.pack','entities.json','model.json','network.json'];
const assets=Object.fromEntries(await Promise.all(names.map(async (f,i)=>[f,await readFile(path.join(i<2?twin:space,f))])));
const graph=JSON.parse(assets['network.json']);
assert.equal(graph.format,'wayfind-graph/2');
const manifest=JSON.parse(assets['manifest.json']);
const base=manifest.origin_lonlat;
const score=p=>Math.hypot(p[0]-base[0],p[1]-base[1]);
const candidates=graph.edges.filter(([a,b,m,flags])=>
  graph.nodes[a][2]===0 && graph.nodes[b][2]===0 && m>=2.6 && m<=5.6 && flags&graph.flags.walk)
  .map(([a,b])=>[graph.nodes[a].slice(0,2),graph.nodes[b].slice(0,2)])
  .sort((a,b)=>score(a[0])-score(b[0])).slice(0,42);
assert.ok(candidates.length);
const routeCandidates='route-candidates.json';
assets[routeCandidates]=Buffer.from(JSON.stringify(candidates));
const page='<!doctype html><meta charset="utf-8"><style>body{margin:0}canvas{width:460px;height:305px}</style><canvas></canvas>';
await mkdir(out,{recursive:true});
const server=http.createServer(async(req,res)=>{
  try {
    const name=new URL(req.url,'http://localhost').pathname;
    if (name==='/') return res.writeHead(200,{'Content-Type':'text/html'}).end(page);
    const bytes=assets[name.slice(1)];
    if (name==='/twin.pack') {
      const range=/^bytes=(\d+)-(\d+)$/.exec(req.headers.range??'');
      if (!range || +range[1]>+range[2] || +range[2]>=bytes.length) return res.writeHead(416).end();
      const [a,b]=range.slice(1).map(Number);
      return res.writeHead(206,{'Content-Type':'application/octet-stream','Content-Range':`bytes ${a}-${b}/${bytes.length}`}).end(bytes.subarray(a,b+1));
    }
    if (bytes) return res.writeHead(200,{'Content-Type':'application/json'}).end(bytes);
    const local=path.resolve(root,'.'+name);
    if (!local.startsWith(root+path.sep)) return res.writeHead(404).end();
    const mime={'.mjs':'text/javascript','.js':'text/javascript','.wasm':'application/wasm'};
    return res.writeHead(200,{'Content-Type':mime[path.extname(local)]??'application/octet-stream'}).end(await readFile(local));
  } catch (error) {
    if (!res.headersSent) res.writeHead(404);res.end();
  }
});
const sleep=ms=>new Promise(resolve=>setTimeout(resolve,ms));
async function until(fn,ms=25000) {
  const end=Date.now()+ms;
  do { const got=await fn(); if (got)return got; await sleep(35); } while(Date.now()<end);
  throw Error('Browser timed out');
}
server.listen(0,'127.0.0.1');await once(server,'listening');
try {
  for (const backend of backends) {
    const profile=await mkdtemp(path.join(out,'h1-profile-'));
    const child=spawn(chrome,['--headless=new','--no-sandbox','--disable-dev-shm-usage',
      '--disable-background-networking','--no-first-run','--disable-extensions',
      '--use-gl=angle','--use-angle=swiftshader','--enable-unsafe-swiftshader','--enable-unsafe-webgpu',
      ...(backend==='WebGPU' ? ['--use-webgpu-adapter=swiftshader','--use-vulkan=swiftshader','--enable-features=Vulkan'] : []),
      '--user-data-dir='+profile,'--remote-debugging-port=0','about:blank'],{stdio:['ignore','ignore','pipe']});
    let log='';child.stderr.on('data',chunk=>{if(log.length<12000) log+=chunk;});
    let ws;
    try {
      const port=await until(async()=>{
        if(child.exitCode!==null)throw Error('Chromium exited: '+log);
        try{return (await readFile(path.join(profile,'DevToolsActivePort'),'utf8')).split(/\r?\n/)[0];}
        catch{return null;}
      });
      const socket=(await (await fetch('http://127.0.0.1:'+port+'/json/list')).json()).find(t=>t.type==='page');
      ws=new WebSocket(socket.webSocketDebuggerUrl);
      await new Promise((resolve,reject)=>{ws.onopen=resolve;ws.onerror=reject;});
      let seq=0;const waiting=new Map();
      const cdp=(method,params={})=>new Promise((resolve,reject)=>{
        const id=++seq;const timer=setTimeout(()=>{waiting.delete(id);reject(Error('CDP timeout: '+method));},120000);
        waiting.set(id,{resolve,reject,timer});ws.send(JSON.stringify({id,method,params}));
      });
      ws.onmessage=event=>{
        const m=JSON.parse(event.data),p=waiting.get(m.id);
        if(p) {waiting.delete(m.id);clearTimeout(p.timer);m.error?p.reject(Error(m.error.message)):p.resolve(m.result);}
      };
      const evaluate=async expression=>{
        const r=await cdp('Runtime.evaluate',{expression,awaitPromise:true,returnByValue:true});
        if(r.exceptionDetails) throw Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
        return r.result.value;
      };
      await cdp('Page.enable'); await cdp('Runtime.enable');
      await cdp('Emulation.setDeviceMetricsOverride',{width:520,height:380,deviceScaleFactor:1,mobile:false});
      if(backend==='WebGL2')await cdp('Page.addScriptToEvaluateOnNewDocument',{source:"Object.defineProperty(navigator,'gpu',{value:undefined})"});
      await cdp('Page.navigate',{url:'http://127.0.0.1:'+server.address().port+'/'});
      await until(()=>evaluate("document.querySelector('canvas')!==null"));
      const receipt=await evaluate(`(async()=>{
        const [{attach},cs,entities,model,network]=await Promise.all([
          import('/twinview.js'),fetch('/route-candidates.json').then(r=>r.json()),
          fetch('/entities.json').then(r=>r.json()),fetch('/model.json').then(r=>r.json()),
          fetch('/network.json').then(r=>r.json()),
        ]);
        const tick=()=>new Promise(requestAnimationFrame);
        const wait=async(fn,ms=25000)=>{
          const end=performance.now()+ms;
          while(performance.now()<end){const got=fn();if(got)return got;await tick();}
          throw Error('walking condition timed out: '+JSON.stringify(window.walk.getWalkState()));
        };
        const r=await attach(document.querySelector('canvas'),{manifestUrl:'/manifest.json',packUrl:'/twin.pack',
          interactive:false,camera:{center:cs[0][0],zoom:28,bearing:0,pitch:25}});
        window.walk=r;
        let stats; r.onFrame(x=>{stats=x;});
        const report=r.setWalkWorld({entities,model,network});
        if(report.floors<1||report.usablePassages<1)throw Error('published walking sources were not installed');
        const rejects=(input,needle)=>{
          let message='';
          try {r.setWalkWorld(input);} catch(error) {message=String(error);}
          if(!message.includes(needle))throw Error('expected '+needle+', got '+message);
        };
        rejects({entities,indoor:model,network},'model.json, not indoor');
        const mismatch=structuredClone(model);
        const firstFloor=Object.values(mismatch.floors)[0];
        firstFloor.level+=100;
        rejects({entities,model:mismatch,network},'level mismatch');
        rejects({entities,model,network:{...network,format:'wayfind-graph/1'}},'requires Wayfind graph/2');
        let pick=null;
        for (const edge of cs) {
          r.jumpTo({center:edge[0],zoom:28});
          await tick();await tick();await tick();
          const state=r.getWalkState();
          if(stats?.error)throw Error(stats.error);
          if(state?.firstPersonWeight>.99&&r.walkTo(edge[1])){
            pick={edge,from:state.footM};
            break;
          }
        }
        if(!pick)throw Error('no directly supported outdoor candidate');
        const first=await wait(()=>r.getWalkState()?.progress.phase==='arrived'&&r.getWalkState());
        if(Math.hypot(first.footM[0]-pick.from[0],first.footM[1]-pick.from[1])<1.8)throw Error('walkTo did not move');
        r.follow([pick.edge[1],pick.edge[0]]);
        await wait(()=>r.getWalkState()?.progress.phase==='walking');
        const back=await wait(()=>r.getWalkState()?.progress.phase==='arrived'&&r.getWalkState());
        if(Math.hypot(back.footM[0]-pick.from[0],back.footM[1]-pick.from[1])>.35)throw Error('follow did not return');
        const input=r.input;
        input.push({type:'key',key:'KeyW',pressed:true});
        await wait(()=>Math.hypot(r.getWalkState().footM[0]-back.footM[0],r.getWalkState().footM[1]-back.footM[1])>.22);
        input.push({type:'key',key:'KeyW',pressed:false});
        r.jumpTo({zoom:18});
        const high=await wait(()=>r.getWalkState()?.firstPersonWeight===0&&r.getWalkState());
        return {report,backend:stats.backend,adapter:stats.adapter,eye:first.eyeOverSupportM,
          firstDistance:Math.hypot(first.footM[0]-pick.from[0],first.footM[1]-pick.from[1]),
          returnError:Math.hypot(back.footM[0]-pick.from[0],back.footM[1]-pick.from[1]),
          supportedInput:true,rejectedInvalidReplacement:true,zoomOutWeight:high.firstPersonWeight};
      })()`);
      assert.equal(receipt.backend,backend);
      assert.ok(Math.abs(receipt.eye-1.6)<0.01);
      await writeFile(path.join(out,backend+'.json'),JSON.stringify(receipt,null,2)+'\n');
      if (process.env.CAMERA_AXIS_REPLAY === '1') {
        const gate = [118.92619343211851,32.10846553148711], library = [118.9267673,32.1135191];
        const spawn = await evaluate(`(async()=>{
          window.walk.dispose();
          const canvas=document.querySelector('canvas'), next=canvas.cloneNode();
          canvas.replaceWith(next);
          const [{attach}, entities, model, network] = await Promise.all([
            import('/twinview.js'),fetch('/entities.json').then(r=>r.json()),
            fetch('/model.json').then(r=>r.json()),fetch('/network.json').then(r=>r.json()),
          ]);
          const r=await attach(next,{manifestUrl:'/manifest.json',packUrl:'/twin.pack',interactive:false,
            camera:{pitch:83,bearing:0},walkWorld:{entities,model,network,settings:{airNavigation:true}},
            spawn:{position:${JSON.stringify(gate)},level:0}});
          window.walk=r;
          window.axis={stats:null};r.onFrame(x=>{window.axis.stats=x;});
          return {camera:r.getCamera(),state:r.getWalkState()};
        })()`);
        assert.equal(spawn.camera.pitch,83);
        assert.ok(spawn.state?.footM && Math.abs(spawn.state.eyeOverSupportM-1.6)<1e-5);
        const saveShot=async name=>{
          const png=await cdp('Page.captureScreenshot',{format:'png',captureBeyondViewport:false});
          await writeFile(path.join(out,`${backend}-${name}.png`),Buffer.from(png.data,'base64'));
        };
        await saveShot('gate');
        const flight = await evaluate(`(async()=>{
          const r=window.walk, center=${JSON.stringify(library)}, heights=[];
          const off=r.onWalk(s=>heights.push(s.eyeOverSupportM));
          await new Promise(resolve=>{
            const unbind=r.on('moveend',()=>{unbind();resolve();});
            r.flyTo({center,pitch:0,heightAboveGroundM:500,duration:2400,essential:true});
          });
          await new Promise(requestAnimationFrame);
          off();
          return {pose:r.getCamera(),height:r.getWalkState().eyeOverSupportM,
            sampledFrames:heights.length, peak:Math.max(...heights),stats:window.axis.stats};
        })()`);
        assert.deepEqual(flight.pose.center,library);
        assert.ok(Math.abs(flight.height-500)<0.0001 && flight.sampledFrames>5);
        assert.equal(flight.stats.backend,backend);
        assert.equal(flight.stats.error,null);
        await saveShot('library-500');
        await writeFile(path.join(out,`${backend}-axis.json`),JSON.stringify({spawn,flight},null,2)+'\n');
      }
      console.log(backend,receipt);
      await evaluate('window.walk.dispose()');
    } finally {
      ws?.close(); child.kill();
      if(child.exitCode===null) await once(child,'exit');
      await rm(profile,{recursive:true,force:true,maxRetries:3});
    }
  }
} finally {
  server.closeAllConnections();await new Promise(resolve=>server.close(resolve));
}
