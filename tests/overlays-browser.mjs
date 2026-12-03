// Serial Chrome test: exact colors on the synthetic grade, real holes/IDs in the pinned campus pack.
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
if (!out) throw Error('Usage: node tests/overlays-browser.mjs CHROME SDK OUT [CAMPUS_PACK_DIR]');
await mkdir(out,{recursive:true});
const sample = fixture(), root = path.resolve(sdk);
const actual = JSON.parse(await readFile(new URL('./fixtures/teaching4-overlay.json',import.meta.url),'utf8'));
const campus = campusDir ? {
  manifest: JSON.parse(await readFile(path.join(campusDir,'manifest.json'),'utf8')),
  pack: await readFile(path.join(campusDir,'twin.pack')),
} : null;
const mime={'.js':'text/javascript','.mjs':'text/javascript','.wasm':'application/wasm'};
const page='<!doctype html><meta name="viewport" content="width=device-width,initial-scale=1">'
  +'<style>body{margin:0}canvas{position:fixed;inset:0;width:100%;height:100%}</style><canvas></canvas>';
const sleep=ms=>new Promise(resolve=>setTimeout(resolve,ms));
const server=http.createServer(async(req,res)=>{
  const name=new URL(req.url,'http://localhost').pathname;
  try {
    if(name==='/') {res.writeHead(200,{'Content-Type':'text/html'}).end(page);return;}
    const src=name.startsWith('/campus/')?campus:sample;
    if(src&&name.endsWith('/manifest.json')) {
      res.writeHead(200,{'Content-Type':'application/json'}).end(JSON.stringify(src.manifest));return;
    }
    if(src&&name.endsWith('/twin.pack')) {
      const m=/^bytes=(\d+)-(\d+)$/.exec(req.headers.range||'');
      if(!m){res.writeHead(416).end();return;}
      const a=+m[1],b=+m[2];
      res.writeHead(206,{'Content-Type':'application/octet-stream','Content-Range':`bytes ${a}-${b}/${src.pack.length}`})
        .end(src.pack.subarray(a,b+1));return;
    }
    const file=path.resolve(root,'.'+name);
    if(!file.startsWith(root+path.sep)){res.writeHead(404).end();return;}
    res.writeHead(200,{'Content-Type':mime[path.extname(file)]||'application/octet-stream'}).end(await readFile(file));
  } catch {if(!res.headersSent)res.writeHead(404);res.end();}
});
const at=(x,y)=>shiftCenter(physicalOrigin,x,y);
const box=(x0,y0,x1,y1)=>[[x0,y0],[x1,y0],[x1,y1],[x0,y1],[x0,y0]].map(([x,y])=>at(x,y));
const polygon=(...coordinates)=>({type:'Polygon',coordinates});
const shell=polygon(box(-19,0,-5,12));
const floor={building:'test/A',level:2,heightM:16,levels:4,shell,
  plate:polygon(shell.coordinates[0],box(-10,7,-7,10)),
  rooms:[{id:'model-room-203',color:'#16A58B',geometry:polygon(box(-18,2,-11,7),box(-16,3,-14,5))}],
  cores:[{kind:'stairs',geometry:polygon(box(-18,8,-16,11))}]};
const routes=[[at(-25,6),at(0,6),at(21,6)],[at(-25,-9),at(21,-9)]];
const point=(x,y,z)=>[...at(x,y),z];
const synthetic={
  route:point(2,6,4), underBuilding:point(-12,6,20), alternate:point(-19,-9,4),
  room:point(-17,4,9.86), roomHole:point(-15,4,8.18), plateHole:point(-8.5,8.5,4), core:point(-17,9,9.02),
  vertical:point(-17,9.8,11.3),
};
const indoors = [at(-23,8),{position:at(-17,9.8),level:2,heightM:8.18,building:'test/A'},
  {position:at(-17,9.8),level:3,heightM:12.18,building:'test/A'}];
const day=['#1F6FEB','#FFFFFF','#A9C7F7'];
const night=['#5B9BFF','#141619','#2F4A73'];
const dist=(a,b)=>Math.max(...a.map((v,i)=>Math.abs(v-b[i])));
const rgb=hex=>hex.slice(1).match(/../g).map(x=>parseInt(x,16));

server.listen(0,'127.0.0.1');
await once(server,'listening');
try {
  const failures=[];
  for(const backend of ['WebGPU','WebGL2']) {
    try { await probe(backend,`http://127.0.0.1:${server.address().port}/`); }
    catch(error) { console.error(backend,error); failures.push(error); }
  }
  if(failures.length) throw new AggregateError(failures,'overlay browser proof failed');
} finally {server.closeAllConnections();await new Promise(resolve=>server.close(resolve));}

async function probe(backend,url) {
  const profile=await mkdtemp(path.join(tmpdir(),'campus-overlays-'));
  const child=spawn(path.resolve(chrome),['--headless=new','--user-data-dir='+profile,'--remote-debugging-port=0',
    '--remote-debugging-address=127.0.0.1','--disable-extensions','--no-first-run','--disable-background-networking',
    '--no-sandbox','--window-size=920,650','about:blank'],{stdio:'ignore'});
  let ws;
  const errors=[];
  try {
    let port;
    for(let i=0;i<130&&!port;i++) {
      try {port=(await readFile(path.join(profile,'DevToolsActivePort'),'utf8')).split(/\r?\n/)[0];}
      catch {await sleep(100);}
    }
    assert.ok(port,'Chrome debug port unavailable');
    const endpoint='http://127.0.0.1:'+port;
    const tab=(await(await fetch(endpoint+'/json/list')).json()).find(p=>p.type==='page');
    ws=new WebSocket(tab.webSocketDebuggerUrl);
    await new Promise((resolve,reject)=>{ws.onopen=resolve;ws.onerror=reject;});
    let seq=0;const tasks=new Map();
    const cdp=(method,params={})=>new Promise((resolve,reject)=>{
      tasks.set(++seq,{resolve,reject});ws.send(JSON.stringify({id:seq,method,params}));
    });
    ws.onmessage=event=>{
      const m=JSON.parse(event.data),p=tasks.get(m.id);
      if(p){tasks.delete(m.id);if(m.error)p.reject(Error(m.error.message));else p.resolve(m.result);}
      if(m.method==='Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.exception?.description);
      if(m.method==='Log.entryAdded'&&m.params.entry.level==='error'&&m.params.entry.source!=='network') errors.push(m.params.entry.text);
    };
    const js=async expression=>{
      const r=await cdp('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});
      if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description||r.exceptionDetails.text);
      return r.result.value;
    };
    await cdp('Page.enable');await cdp('Runtime.enable');await cdp('Log.enable');
    await cdp('Emulation.setDeviceMetricsOverride',{width:820,height:540,deviceScaleFactor:1,mobile:false});
    if(backend==='WebGL2')await cdp('Page.addScriptToEvaluateOnNewDocument',{
      source:"Object.defineProperty(navigator,'gpu',{value:undefined})",
    });
    await cdp('Page.navigate',{url});
    await sleep(600);
    await js(`(async()=>{
      const {attach}=await import('/twinview.js');
      window.points=${JSON.stringify(synthetic)};
      window.input=${JSON.stringify(floor)};
      window.paths=${JSON.stringify(routes)};
      window.indoors=${JSON.stringify(indoors)};
      window.actual=${JSON.stringify(actual)};
      window.waitDraw=async(n=4)=>{for(let i=0;i<n;i++)await new Promise(requestAnimationFrame);return stats;};
      window.boot=async(base,center,zoom,pitch)=>{
        window.r?.dispose();
        const prev=document.querySelector('canvas'),c=prev.cloneNode();prev.replaceWith(c);
        window.r=await attach(c,{manifestUrl:base+'/manifest.json',packUrl:base+'/twin.pack'});
        r.setCamera({...r.getCamera(),center,zoom,pitch,bearing:0});
        window.stats=null;r.onFrame(s=>window.stats=s);r.setTime(new Date('2026-06-21T12:00:00+08:00'));
        return await waitDraw(8);
      };
      window.hit=p=>{const pt=r.project(p);return pt?r.pick(pt.x,pt.y):null;};
      return await boot('',${JSON.stringify(physicalOrigin)},19.2,0);
    })()`);
    assert.equal(await js('stats.backend'),backend);
    const photo=async(name,targets)=>{
      const img=await cdp('Page.captureScreenshot',{format:'png'});
      await writeFile(path.join(out,`${backend}-${name}.png`),Buffer.from(img.data,'base64'));
      if(!targets)return;
      return js(`(async()=>{
        const im=await createImageBitmap(await(await fetch('data:image/png;base64,${img.data}')).blob());
        const c=new OffscreenCanvas(im.width,im.height),g=c.getContext('2d',{willReadFrequently:true});g.drawImage(im,0,0);
        const sample=(x,y)=>Array.from(g.getImageData(Math.round(x),Math.round(y),1,1).data.slice(0,3));
        return ${JSON.stringify(targets)}.map(id=>{
          const p=r.project(points[id]);return [sample(p.x,p.y),
            ...[-5,-4,-3,3,4,5].map(d=>sample(p.x,p.y+d))];
        });
      })()`);
    };
    const before=await photo('baseline',['underBuilding','route']);
    const routeStats=await js('(async()=>{r.setRoutes(paths,0);return await waitDraw()})()');
    assert.equal(routeStats.error,null);
    const ds=await photo('day-route',['route','alternate','underBuilding']);
    assert.ok(dist(ds[0][0],rgb(day[0]))<=2,JSON.stringify(ds));
    assert.ok(ds[0].slice(1).some(p=>dist(p,rgb(day[1]))<=2),JSON.stringify(ds));
    assert.ok(dist(ds[1][0],rgb(day[2]))<=2,JSON.stringify(ds));
    assert.deepEqual(ds[2][0],before[0][0],'route must not paint on the building in front of it');
    await js("(async()=>{r.setTime(new Date('2026-06-21T00:00:00+08:00'));return await waitDraw()})()");
    const ns=await photo('night-route',['route','alternate']);
    assert.ok(dist(ns[0][0],rgb(night[0]))<=2,JSON.stringify(ns));
    assert.ok(ns[0].slice(1).some(p=>dist(p,rgb(night[1]))<=2),JSON.stringify(ns));
    assert.ok(dist(ns[1][0],rgb(night[2]))<=2,JSON.stringify(ns));
    const cleared=await js(`(async()=>{
      r.setRoutes([],0);r.setTime(new Date('2026-06-21T12:00:00+08:00'));
      await waitDraw();
      const before=hit(points.underBuilding);
      r.setFloor(input);
      const unpresented=hit(points.underBuilding);
      await waitDraw();
      return {before,unpresented,base:r.buildingBaseHeight('test/A'),roomHeight:r.floorRoomHeight()};
    })()`);
    assert.deepEqual(cleared.before,cleared.unpresented,'pick uses last presented scene');
    assert.equal(cleared.base,4);
    assert.ok(Math.abs(cleared.roomHeight-9.86)<0.0001);
    assert.deepEqual(await js('hit(points.room)'),{building:'test/A',room:'model-room-203'});
    assert.deepEqual(await js('hit(points.roomHole)'),{building:'test/A',room:null});
    assert.deepEqual(await js('hit(points.plateHole)'),{building:null,room:null});
    assert.deepEqual(await js('hit(points.core)'),{building:'test/A',room:null});
    await photo('open-room');
    await js('(async()=>{r.setFloorView(0,.52);await waitDraw()})()');
    assert.deepEqual(await js('hit(points.room)'),{building:'test/A',room:null},'visible lid blocks room pick');
    await photo('partly-lifted-lid');
    const transitioned=await js(`(async()=>{
      r.setFloorView(.5,0,6);
      r.setFloor({...input,modelColor:'#E3E5E8'});
      await waitDraw();
      const through=hit([...points.room.slice(0,2),r.floorRoomHeight()]);
      const height=r.floorRoomHeight();
      r.setHidden(['test/A']);r.setFloor(null);await waitDraw();
      const hidden=hit(points.underBuilding);r.setHidden([]);await waitDraw();
      return {through,height,hidden,restored:hit(points.underBuilding)};
    })()`);
    assert.ok(Math.abs(transitioned.height-11.86)<.0001);
    assert.equal(transitioned.through.room,'model-room-203');
    assert.equal(transitioned.hidden.building,null);
    assert.equal(transitioned.restored.building,'test/A');
    await js(`(async()=>{
      r.setCamera({...r.getCamera(),pitch:39});
      r.setRoutes([indoors],0);await waitDraw();
    })()`);
    const closedIndoor=await photo('indoor-route-closed',['vertical']);
    assert.ok(dist(closedIndoor[0][0],rgb(day[0]))>8,'roof must hide the indoor route');
    await js(`(async()=>{r.setFloor(input);await waitDraw();})()`);
    const openIndoor=await photo('indoor-route-cut',['vertical']);
    assert.ok(dist(openIndoor[0][0],rgb(day[0]))<=2,
      `vertical lift remains at the same XY with authored Z: ${JSON.stringify(openIndoor)}`);
    await js(`(async()=>{
      r.setFloor({...input,level:3});await waitDraw();
    })()`);
    assert.ok(Math.abs(await js('r.floorRoomHeight()')-13.86)<.0001);
    let actualResult;
    if(campus) {
      actualResult=await js(`(async()=>{
        await boot('/campus',actual.roomProbe,18.6,0);
        r.setFloor(actual.floor);await waitDraw(12);
        const height=r.floorRoomHeight();
        const room=hit([...actual.roomProbe,height]);
        const hole=hit([...actual.holeProbe,height]);
        return {room,hole,height,base:r.buildingBaseHeight(actual.floor.building),error:stats.error};
      })()`);
      assert.equal(actualResult.room.room,actual.floor.rooms[0].id,JSON.stringify(actualResult));
      assert.notEqual(actualResult.hole.building,actual.floor.building,JSON.stringify(actualResult));
      assert.equal(actualResult.error,null);
      await photo('actual-courtyard');
      const bridge=await js(`(async()=>{
        r.setFloor(null);
        r.setCamera({...r.getCamera(),center:actual.bridge[3],zoom:19.3,pitch:31});
        r.setRoutes([actual.bridge],0);await waitDraw(32);
        const water=r.groundHeight(actual.bridge[3]);
        points.deck=[...actual.bridge[3],actual.bridgeDeckHeightM];
        return {error:stats.error,backend:stats.backend,water,deck:actual.bridgeDeckHeightM};
      })()`);
      assert.equal(bridge.error,null);
      assert.ok(Math.abs(bridge.water-actual.bridgeCameraWaterM)<.03,JSON.stringify(bridge));
      const d=await photo('actual-bridge',['deck']);
      assert.ok(dist(d[0][0],rgb(day[0]))<=2,JSON.stringify({bridge,d}));
      actualResult.bridge={...bridge,pixel:d[0][0]};
    }
    assert.equal(await js('stats.error'),null);
    await js('r.dispose()');
    assert.deepEqual(errors,[]);
    await writeFile(path.join(out,`${backend}.json`),JSON.stringify({ds,ns,cleared,transitioned,closedIndoor,openIndoor,actualResult},null,2));
    console.log(backend,'route palette and building occlusion, floor/lid, real room & courtyard');
  } catch(e){if(errors.length)console.error(errors.join('\n'));throw e;}
  finally {
    ws?.close();
    if(child.pid&&child.exitCode===null) {
      if(process.platform==='win32')spawnSync('taskkill',['/PID',String(child.pid),'/T','/F'],{stdio:'ignore'});
      else child.kill();
    }
    await rm(profile,{recursive:true,force:true,maxRetries:4,retryDelay:200}).catch(()=>{});
  }
}
