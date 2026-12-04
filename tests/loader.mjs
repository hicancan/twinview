import test from 'node:test';
import assert from 'node:assert/strict';
import {openRenderer,eagerReceiver} from '../web/loader.mjs';

const wire=()=>Uint8Array.from([12,34,56,78]);
function options({hasGpu=true,error,scene=Promise.resolve({raw:'manifest',eagerWire:wire()}),
  invalid=false,staging=false,badBind=false,die=false,mode='auto'}={}) {
  const calls=[], workers=[], events=[], inputs=[], canv={}, fresh={};
  class Receiver {
    constructor(raw,header){assert.equal(raw,'manifest');assert.equal(header,'header');this.writes=[];inputs.push(this);}
    write(k,o,b){ if(staging)throw Error('invalid field layout');this.writes.push([k,o,[...b]]); }
    free(){this.freed=true;}
  }
  return {calls,workers,events,inputs,opts:{hasGpu,canvas:canv,scene,mode,replace:()=>{events.push('replace');return fresh;},
    load:async variant=>{calls.push(variant);return {default:async()=>{},compiledModule:()=>variant,EagerReceiver:Receiver,
      Viewer:{create_prepared:async(v,r,gl)=>{events.push(v===canv?'original':'fresh',gl?'gl':'gpu');
        assert.ok(!r.freed);assert.deepEqual(r.writes,[[1,0,[0,1]]]);r.consumed=true;
        if(error&&!gl)throw error;return {variant,free(){}};}}};},
    workerFactory:variant=>{
      const w={terminate(){this.stopped=true;},postMessage(m,x=[]){
        const msg=structuredClone(m,{transfer:x});events.push(msg.kind);
        queueMicrotask(()=>{
          const send=r=>w.onmessage({data:r});
          if(msg.kind==='bind') {
            if(badBind&&variant==='webgpu-only')return w.onerror({message:'worker script unavailable'});
            assert.equal(msg.module,variant);return send({kind:'bound'});
          }
          if(msg.kind==='eager'){
            if(die)return w.onerror({message:'bad worker eager'});
            if(invalid)return send({kind:'error',error:'invalid NJTS'});
            assert.deepEqual(msg.bytes,wire());return send({kind:'eager',header:'header',
              fields:[new Uint8Array(0),Uint8Array.from([0,1])],strides:[48,2]});
          }
        });}};
      workers.push(w);return w;
    }}};
}
test('success starts one small producer and reuses its compiled wasm',async()=>{
  const {calls,workers,events,opts}=options();const {viewer,variant,channel}=await openRenderer(opts);
  assert.equal(variant,'webgpu-only');assert.equal(viewer.variant,variant);assert.deepEqual(calls,[variant]);
  assert.deepEqual(events,['bind','eager','original','gpu']);assert.equal(workers.length,1);
  channel.dispose();assert.ok(workers[0].stopped);
});
test('missing GPU imports only the dual bundle and starts one producer',async()=>{
  const {calls,workers,events,opts}=options({hasGpu:false});
  const r=await openRenderer(opts);assert.equal(r.variant,'dual');assert.equal(r.gl,true);
  assert.deepEqual(calls,['dual']);assert.deepEqual(events,['bind','eager','original','gl']);assert.equal(workers.length,1);r.channel.dispose();
});
test('a failed adapter changes canvas + receiver but never rebakes/refetches eager, restarts the worker, or detaches the packet fields',async()=>{
  const {calls,events,workers,inputs,opts}=options({error:Error('device refused')});
  const {gl,channel}=await openRenderer(opts);assert.ok(gl);assert.deepEqual(calls,['webgpu-only','dual']);
  assert.deepEqual(events,['bind','eager','original','gpu','replace','fresh','gl']);
  assert.equal(inputs.length,2);assert.ok(inputs.every(r=>r.consumed));assert.equal(workers.length,1);
  assert.deepEqual(inputs[0].writes,inputs[1].writes);channel.dispose();
});
test('dual-only distribution reuses same glue/module on a device retry',async()=>{
  const {calls,workers,opts}=options({mode:'dual',error:Error('refused')});
  const r=await openRenderer(opts);assert.ok(r.gl);assert.deepEqual(calls,['dual']);assert.equal(workers.length,1);r.channel.dispose();
});
test('a small Worker module-load failure can retry on the dual backend before transfer',async()=>{
  const {calls,events,workers,opts}=options({badBind:true});
  const r=await openRenderer(opts);assert.ok(r.gl);assert.deepEqual(calls,['webgpu-only','dual']);
  assert.deepEqual(events,['bind','replace','bind','eager','fresh','gl']);assert.ok(workers[0].stopped);
  r.channel.dispose();
});
test('failed ranges, bad compressed geometry and invalid receiver layout cannot launch a fallback',async()=>{
  for(const [extra,msg] of [[{scene:Promise.reject(Error('bad range'))},/bad range/],[{invalid:true},/NJTS/],
    [{die:true},/bad worker/],[{staging:true},/invalid field/]]){
    const {calls,opts,inputs,workers}=options(extra);
    await assert.rejects(openRenderer(opts),msg);
    assert.deepEqual(calls,['webgpu-only']);assert.ok(workers.every(w=>w.stopped));
    if(extra.staging)assert.ok(inputs[0].freed);
  }
});
test('small-only distribution rejects a missing adapter; no dual code is loaded',async()=>{
  const {calls,workers,opts}=options({hasGpu:false,mode:'webgpu-only'});await assert.rejects(openRenderer(opts),/unavailable/);
  assert.equal(calls.length,0);assert.equal(workers.length,0);
});
test('slow transfer writes are aligned, bounded and separated by real task yields',async()=>{
  const parts=[],turns=[];let now=0;
  class Receiver{write(k,o,b){parts.push([k,o,b.byteLength]);now+=3;}}
  const fields=[new Uint8Array(48*29001),new Uint8Array(44*7621)];
  const strides=[48,44];
  await eagerReceiver({EagerReceiver:Receiver},'raw',{fields,strides},
    {now:()=>now,yieldTurn:()=>new Promise(r=>setImmediate(()=>{turns.push(parts.length);r();}))});
  assert.ok(turns.length>=3);
  for (const [kind,b] of fields.entries()) {
    let n=0; for(const [k,off,len] of parts)if(k===kind){
      assert.equal(off,n);assert.ok(len<=256*1024 && len%strides[k]===0);n+=len;
    }assert.equal(n,b.length);
  }
});
test('GPU startup and Worker preparation overlap; no presentation before both',async()=>{
  const {calls,opts}=options(), load=opts.load, workerFactory=opts.workerFactory;
  let resolveDevice,resolveEager,receiver,retired=0,fired=0;
  opts.load=async variant=>{
    const m=await load(variant);m.Viewer.prepare_device=()=>new Promise(r=>{resolveDevice=()=>{
      r({finish:async ri=>{receiver=ri;fired++;return {free(){}};},free(){retired++;}});
    };});
    m.Viewer.create_prepared=()=>assert.fail('second device creation');
    return m;
  };
  opts.workerFactory=variant=>{
    const w=workerFactory(variant),send=w.postMessage.bind(w);
    w.postMessage=(m,x)=>m.kind==='eager'?resolveEager=()=>send(m,x):send(m,x);
    return w;
  };
  const next=openRenderer(opts);
  while(!resolveEager||!resolveDevice)await new Promise(r=>setImmediate(r));
  assert.equal(fired,0);resolveDevice();await new Promise(r=>setImmediate(r));assert.equal(fired,0);
  resolveEager();const v=await next;assert.equal(calls.length,1);assert.equal(fired,1);assert.equal(retired,0);
  assert.deepEqual(receiver.writes,[[1,0,[0,1]]]);v.channel.dispose();
});
test('scene failure retires a late device without waiting for it or speculating another package',async()=>{
  const {calls,opts}=options({invalid:true}), load=opts.load;let resolveDevice,retired=0;
  opts.load=async v=>{
    const m=await load(v);m.Viewer.prepare_device=()=>new Promise(r=>{resolveDevice=()=>r({free(){retired++;}});});return m;
  };
  await assert.rejects(openRenderer(opts),/NJTS/);assert.deepEqual(calls,['webgpu-only']);
  resolveDevice();await new Promise(r=>setImmediate(r));assert.equal(retired,1);
});
test('early adapter refusal frees unconsumed primary receiver; cross-backend retry uses original worker packet',async()=>{
  const {calls,opts,workers,inputs}=options(),load=opts.load;
  opts.load=async v=>{
    const m=await load(v);m.Viewer.prepare_device=async(_c,gl)=>{
      if(!gl)throw Error('device refused');
      return {finish:async r=>{r.consumed=true;return {free(){}};},free(){assert.fail('consumed device');}};
    };return m;
  };
  const r=await openRenderer(opts);assert.ok(r.gl);assert.deepEqual(calls,['webgpu-only','dual']);
  assert.equal(workers.length,1);assert.ok(inputs[0].freed);assert.ok(inputs[1].consumed);r.channel.dispose();
});
