// Node 22+, isolated Chromium, no npm dependencies.
import assert from 'node:assert/strict';
import {spawn,spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {once} from 'node:events';
import {createReadStream} from 'node:fs';
import {copyFile,mkdir,mkdtemp,readFile,readdir,rm,stat,writeFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {tmpdir} from 'node:os';
import path from 'node:path';

const [, ,chromeArg,dataArg,siteArg,posesArg,outArg,backend='webgpu',adaptive='on',...chromeFlags]=process.argv;
if (!outArg) throw Error('usage: node browser.mjs CHROME DATA BUILT_LIBRARY POSES OUT [webgpu|gl|auto] [on|off] [CHROME_FLAGS...]');
assert.ok(['webgpu','gl','auto'].includes(backend) && ['on','off'].includes(adaptive));
const chrome=path.resolve(chromeArg),data=path.resolve(dataArg),site=path.resolve(siteArg),out=path.resolve(outArg);
const routeInput=process.env.AXIS_ROUTE;
const revision=process.env.AXIS_RENDERER_REVISION;
if(!routeInput || !/^[a-f0-9]{40}$/.test(revision ?? '')){
  throw Error('Set AXIS_ROUTE to the frozen route JSON and AXIS_RENDERER_REVISION to the full library source commit');
}
const runPass=process.env.AXIS_RUN_PASS ?? 'both';
assert.ok(['both','timing','visuals'].includes(runPass));
const hash=bytes=>createHash('sha256').update(bytes).digest('hex');
const fileHash=async file=>hash(await readFile(file));
async function siteDigest(dir){
  const records=[];
  async function scan(relative){
    for(const e of await readdir(path.join(dir,relative),{withFileTypes:true})){
      const child=relative+e.name;
      if(e.isDirectory())await scan(child+'/');
      else if(e.isFile())records.push([child,await fileHash(path.join(dir,child))]);
    }
  }
  await scan('');
  return hash(JSON.stringify(records.sort(([a],[b])=>a<b?-1:a>b?1:0)));
}
const poses=await readFile(posesArg), plan=JSON.parse(poses);
assert.equal(plan.format,'twinview-axis-poses/1');
const {width,height}=plan.frames[0].pose;
assert.ok(Number.isSafeInteger(width) && Number.isSafeInteger(height) && width>0 && height>0);
const keys=['gate','axis','library','500m'];
const provenance={
  mechanism:'web-rAF',renderer_revision:revision,renderer_tree_sha256:await siteDigest(site),
  manifest_sha256:await fileHash(path.join(data,'manifest.json')),
  pack_sha256:await fileHash(path.join(data,'twin.pack')),route_sha256:await fileHash(routeInput),
  poses_sha256:hash(poses),viewport:[width,height],device_pixel_ratio:1,
  iso_time:'2026-06-21T12:00:00+08:00',frozen_animation_seconds:0,
  requested_backend:backend,adaptive_resolution_requested:adaptive,chrome_flags:chromeFlags,
};
const page=await readFile(new URL('./browser-page.mjs',import.meta.url));
await mkdir(out,{recursive:true});
if(runPass!=='visuals')await copyFile(posesArg,path.join(out,'poses.json'));
const profile=await mkdtemp(path.join(tmpdir(),'twin-axis-browser-'));
const recorded=[];
const html=Buffer.from('<!doctype html><meta charset="utf-8"><style>*{margin:0}canvas{display:block}</style><canvas></canvas><script type="module" src="/axis.mjs"></script>');
const mime={'.mjs':'text/javascript','.js':'text/javascript','.wasm':'application/wasm','.json':'application/json'};
function fixed(res, name, body, type) {
  res.setHeader('Content-Type',type);
  res.setHeader('Content-Length',body.length);
  res.once('finish',()=>recorded.push({path:name,status:200,bytes:body.length}));
  res.end(body);
}
const server=createServer(async(req,res)=>{
  try {
    const url=new URL(req.url,'http://127.0.0.1'), name=decodeURIComponent(url.pathname);
    if(req.method!=='GET' || name.includes('\\') || name.split('/').some(p=>p==='..')) {
      res.writeHead(404).end(); return;
    }
    if(name==='/')return fixed(res,name,html,'text/html');
    if(name==='/axis.mjs')return fixed(res,name,page,'text/javascript');
    if(name==='/axis-poses.json')return fixed(res,name,poses,'application/json');
    const roots=name.startsWith('/data/'), base=roots?data:site;
    const file=path.resolve(base,'.'+(roots?name.slice(5):name));
    if (!file.startsWith(base+path.sep) || (roots && !['/data/manifest.json','/data/twin.pack'].includes(name))) {
      res.writeHead(404).end();return;
    }
    const st=await stat(file);
    if (!st.isFile()) { res.writeHead(404).end();return; }
    let a=0,b=st.size-1,code=200;
    if(req.headers.range){
      const m=req.headers.range.match(/^bytes=(\d+)-(\d+)$/);
      if(!m||!Number.isSafeInteger(+m[1])||!Number.isSafeInteger(+m[2])||+m[1]>+m[2]||+m[2]>=st.size){
        res.writeHead(416,{'Content-Range':'bytes */'+st.size}).end();return;
      }
      a=+m[1];b=+m[2];code=206;res.setHeader('Content-Range',`bytes ${a}-${b}/${st.size}`);
    }
    const bytes=b-a+1;
    res.writeHead(code,{'Content-Type':mime[path.extname(file)]||'application/octet-stream',
      'Content-Length':bytes,'Accept-Ranges':'bytes','Cache-Control':'no-store'});
    res.once('finish',()=>recorded.push({path:name,status:code,range:req.headers.range ?? null,bytes}));
    if (bytes === 0) {res.end();return;}
    const body=createReadStream(file,{start:a,end:b});
    body.on('error',()=>res.destroy());
    res.once('close',()=>body.destroy());
    body.pipe(res);
  } catch { if(!res.headersSent)res.writeHead(404).end(); else res.destroy(); }
});
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
async function poll(fn, limit=90000) {
  const end=Date.now()+limit;
  let last;
  while(Date.now()<end){
    try{const r=await fn();if(r)return r;}catch(e){last=e;}
    await sleep(60);
  }
  throw Error('Replay timed out'+(last?': '+last:''));
}
let proc, ws;
try {
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  const siteUrl='http://127.0.0.1:'+server.address().port;
  proc=spawn(chrome,['--headless=new','--user-data-dir='+profile,'--remote-debugging-port=0',
    '--remote-debugging-address=127.0.0.1','--no-first-run','--no-default-browser-check',
    '--disable-extensions','--disable-background-networking',`--window-size=${width},${height}`,
    ...chromeFlags,'about:blank'],{stdio:['ignore','ignore','inherit']});
  const launchError=new Promise((_,reject)=>proc.once('error',reject));
  const port=await Promise.race([launchError,poll(async()=>(await readFile(path.join(profile,'DevToolsActivePort'),'utf8')).split(/\r?\n/)[0],15000)]);
  const cdp='http://127.0.0.1:'+port, version=await (await fetch(cdp+'/json/version')).json();
  const tab=await poll(async()=>(await (await fetch(cdp+'/json/list')).json()).find(t=>t.type==='page'),15000);
  ws=new WebSocket(tab.webSocketDebuggerUrl);
  await new Promise((resolve,reject)=>{ws.onopen=resolve;ws.onerror=reject;});
  let serial=0;
  const pending=new Map();
  ws.onmessage=({data})=>{
    const message=JSON.parse(data);
    if(!message.id)return;
    const job=pending.get(message.id);
    if(!job)return;
    clearTimeout(job[2]);pending.delete(message.id);
    if(message.error)job[1](Error(JSON.stringify(message.error)));else job[0](message.result);
  };
  const command=(method,params={})=>new Promise((resolve,reject)=>{
    const id=++serial;
    const timeout=setTimeout(()=>{pending.delete(id);reject(Error('CDP '+method+' timed out'));},90000);
    pending.set(id,[resolve,reject,timeout]);ws.send(JSON.stringify({id,method,params}));
  });
  const evaluate=async expression=>{
    const r=await command('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});
    if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
    return r.result.value;
  };
  async function navigate(pass,landmark=''){
    const args=new URLSearchParams({pass,landmark,backend:backend==='auto'?'':backend,adaptive});
    const loaded=new URL('/?'+args,siteUrl).href;
    await command('Page.navigate',{url:loaded});
    const result=await poll(()=>evaluate(`location.href===${JSON.stringify(loaded)} &&
      (window.axis?.error || window.axis?.${pass==='timing'?'done':'ready'}) ? window.axis : null`),120000);
    if (result.error) throw Error(result.error);
    return result;
  }
  const capture=async name=>{
    const im=await command('Page.captureScreenshot',{format:'png',clip:{x:0,y:0,width,height,scale:1}});
    await writeFile(path.join(out,name+'.png'),Buffer.from(im.data,'base64'));
  };
  await command('Page.enable');await command('Network.enable');
  await command('Network.setCacheDisabled',{cacheDisabled:true});
  await command('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false});
  let timing;
  if(runPass==='visuals'){
    const before=JSON.parse(await readFile(path.join(out,'capture.json'),'utf8'));
    for(const [k,v] of Object.entries(provenance))assert.deepEqual(before[k],v,'capture changed between passes: '+k);
    assert.equal(before.browser,version.Browser);
    timing=JSON.parse(await readFile(path.join(out,'timing.json'),'utf8'));
  } else {
    timing=await navigate('timing');
  assert.equal(timing.frames.length,plan.frames.length);
  assert.ok(timing.frames.every((row,i)=>i===0||Number.isFinite(row.frame_ms)));
  const bodies=recorded.slice();
  const bytes=rows=>rows.reduce((sum,r)=>sum+r.bytes,0);
  const isScene=r=>r.path.startsWith('/data/');
  const isHarness=r=>['/','/axis.mjs','/axis-poses.json'].includes(r.path);
  const download={scene_body_bytes:bytes(bodies.filter(isScene)),
    renderer_body_bytes:bytes(bodies.filter(r=>!isScene(r)&&!isHarness(r))),
    harness_body_bytes:bytes(bodies.filter(isHarness)),
    note:'HTTP bodies fully served by cold, no-store loopback; excludes response headers and aborted bodies',
    requests:bodies};
  await writeFile(path.join(out,'timing.json'),JSON.stringify({...timing,format:'twinview-axis-timing/1',
    browser:version.Browser,clock:'requestAnimationFrame intervals; CPU loop recorded separately; GPU not fenced in timed pass',
    download,poses_sha256:createHash('sha256').update(poses).digest('hex'),chrome_flags:chromeFlags},null,2)+'\n');
    await writeFile(path.join(out,'capture.json'),JSON.stringify({
      ...provenance,backend:timing.backend,adapter:timing.adapter,browser:version.Browser,
    },null,2)+'\n');
  }
  if(runPass==='timing')process.exitCode=0;
  else {
  const settled={};
  for(const key of keys){
    const preview=await navigate('visuals',key);
    assert.equal(preview.backend,timing.backend);
    assert.equal(preview.adapter,timing.adapter);
    for(let i=0;i<12;i++){
      if(i>0)await evaluate('window.axis.step()');
      await capture(`${key}-probe-${String(i).padStart(2,'0')}`);
    }
    // Explicitly bounded. Coarse-only/rejected tiles due to budget are not forced
    // in a production renderer; the final keyframe shows what remains resident.
    let same=0,last='',status,settleSteps=0;
    for(let n=0;n<4;n++){
      status=await evaluate('window.axis.step(4)');
      settleSteps+=4;
      const current=JSON.stringify([status.bytes,status.chunks,status.residency?.cpuBytes,status.residency?.gpuBytes,status.residency?.preparedPackets]);
      const pending=status.residency &&
        (status.residency.preparedPackets || status.residency.inflightRequests || status.residency.wireReservedBytes);
      same=current===last && !pending?same+1:0;last=current;
    }
    settled[key]={
      stableAcrossMultipleFrames:same>=2,
      settleSteps,
      pendingWorkObservable:status.residency!=null,
      status,
    };
    await capture(key);
    console.log("Captured",key,"after",12+settleSteps,"diagnostic frames; stable="+(same>=2));
  }
  await writeFile(path.join(out,'visuals.json'),JSON.stringify(settled,null,2)+'\n');
  }
} finally {
  ws?.close();
  if(proc?.pid && proc.exitCode===null){
    if(process.platform==='win32')spawnSync('taskkill',['/PID',String(proc.pid),'/T','/F'],{stdio:'ignore'});
    else proc.kill();
  }
  server.close();
  await rm(profile,{recursive:true,force:true,maxRetries:5,retryDelay:200}).catch(()=>{});
}
