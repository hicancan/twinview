import assert from 'node:assert/strict';
import test from 'node:test';
import {detailStream,frameClock,inputPending} from '../web/detail-stream.mjs';
import {runBaker} from '../web/bake-thread.mjs';
const tick=()=>new Promise(r=>setImmediate(r));
const span=(offset,length=1)=>({offset,length,raw_length:32});
const palette=span(1), chunks=[2,3,4,5,6].map(i=>span(i));
const manifest={eager:span(0),palette,chunks};

async function workerRig(){
  const sent=[],began=[],baked=[],tasks=new Map();let closes=0,peak=0,eagers=0;
  const fields=()=>({header:()=>'{}',strides:()=>[1],take:()=>Uint8Array.of(0),free(){}});
  class Baker {
    prepare_eager(){eagers++;return fields();}
    set_palette(){}
    bake(id,raw){assert.equal(raw[0],id);baked.push(id);return fields();}
  }
  const port={postMessage:m=>sent.push(m),close:()=>closes++};
  runBaker(()=>{},Baker,port,(wire,_length,offset)=>{
    if(offset<2)return Promise.resolve(wire);
    const id=offset-2;
    began.push(id);
    return new Promise(resolve=>{
      tasks.set(id,()=>{tasks.delete(id);resolve(Uint8Array.of(id));});
      peak=Math.max(peak,tasks.size);
    });
  });
  const post=(kind,args={})=>port.onmessage({data:{kind,...args}});
  post('bind');post('eager',{raw:JSON.stringify(manifest),bytes:Uint8Array.of(0)});
  await tick();post('palette',{bytes:Uint8Array.of(1)});await tick();
  return {sent,began,baked,post,peak:()=>peak,eagers:()=>eagers,closes:()=>closes,
    run:ids=>post('run',{ids,bytes:Uint8Array.from(ids)}),done:async id=>{tasks.get(id)();await tick();}};
}
test('paused partial Range discards only stale members; two independent inflates and serial bakes follow visibility, not completion order',async()=>{
  const r=await workerRig();
  r.post('hold',{value:true});r.run([0,1,2,3]);
  r.post('view',{ids:[3,1]});assert.deepEqual(r.began,[]);
  assert.deepEqual(r.sent.find(m=>m.kind==='skipped').ids,[0,2]);
  r.post('hold',{value:false});assert.deepEqual(r.began,[3,1]);
  await r.done(1);assert.deepEqual(r.baked,[]);await r.done(3);
  assert.deepEqual(r.baked,[3,1]);assert.equal(r.peak(),2);
  r.post('view',{ids:[0]});r.run([0]);assert.equal(r.began.length,2);
  r.post('ack',{id:3});assert.deepEqual(r.began,[3,1,0]);await r.done(0);
  assert.deepEqual(r.baked,[3,1,0]);assert.equal(r.eagers(),1);assert.equal(r.closes(),0);
  r.post('ack',{id:0});await tick();assert.equal(r.closes(),1,'out-of-order ACK must not advance further work');
});
test('an active inflate becoming stale cannot bake, leak a credit or suppress a later revisit',async()=>{
  const r=await workerRig();r.post('view',{ids:[0,1,2]});r.run([0,1,2]);
  r.post('view',{ids:[2]});await r.done(1);assert.deepEqual(r.began,[0,1,2]);
  await r.done(2);assert.deepEqual(r.baked,[2]);await r.done(0);
  assert.deepEqual(r.sent.filter(m=>m.kind==='skipped').flatMap(m=>m.ids),[1,0]);
  r.post('ack',{id:2});r.post('view',{ids:[0]});r.run([0]);await r.done(0);
  assert.deepEqual(r.baked,[2,0]);assert.equal(r.eagers(),1);assert.equal(r.closes(),0);
});
test('frame budget follows 120 Hz, rejects a missed-vsync spike, and missing input API is not pending input',()=>{
  const end=frameClock();end(0);end(8);end(16);
  assert.ok(end(24)>30 && end(32)<40);
  assert.ok(end(72)<80);
  assert.equal(inputPending({}),false);assert.equal(inputPending({isInputPending(){throw Error();}}),false);
  assert.equal(inputPending({isInputPending(opts){if(opts)throw Error();return true;}}),true);
  assert.equal(inputPending({isInputPending(opts){return opts?.includeContinuous;}}),true);
});
test('a render which spent its whole frame gets no upload; recheck input before writes and before commit',async()=>{
  let item,paused=false,time=50,idleFn;
  const calls=[];
  const channel={subscribe:i=>{item=i;},ack:id=>calls.push('ack'+id),palette:async()=>{},run(){},dispose(){}};
  const viewer={needed:()=>[0],begin_detail(){calls.push('begin');paused=true;},
    write_detail(_kind,_offset,part){calls.push('write'+part.length);paused=true;},finish_detail(){calls.push('finish');}};
  const s=detailStream({viewer,reader:{wireRun:async([v])=>new Uint8Array(v.length)},manifest,channel,
    onInstall:id=>calls.push('install'+id),onError:e=>assert.fail(e),now:()=>time,pending:()=>paused,idle:f=>(idleFn=f,1),cancelIdle(){}});
  s.request('a');await tick();
  item({id:0,fields:[new Uint8Array(96)],strides:[48]});
  s.drain(0);assert.deepEqual(calls,[]);paused=true;idleFn({timeRemaining:()=>3});assert.deepEqual(calls,[]);
  paused=false;time=64;s.drain(64);assert.deepEqual(calls,['begin']);
  paused=false;time=80;s.drain(80);assert.deepEqual(calls,['begin','write96']);
  time=96;s.drain(96);assert.deepEqual(calls,['begin','write96']);paused=false;
  time=112;s.drain(112);assert.deepEqual(calls,['begin','write96','finish','install0','ack0']);s.dispose();
});
test('mixed obsolete wire results release reservations and request only the previously skipped tile on revisit',async()=>{
  let wanted=[0,1,2],receive,discard,release,views=[],runs=[],errors=[],stages=[];
  const sizes=s=>s.reduce((n,p)=>n+p.length,0);
  const channel={subscribe(i,_e,d){receive=i;discard=d;},view:ids=>views.push([...ids]),
    palette:async()=>{},ack:id=>stages.push(id),run:ids=>runs.push([...ids]),dispose(){}};
  const requests=[];
  const s=detailStream({viewer:{needed:()=>wanted,begin_detail(){},finish_detail(){}},channel,manifest,
    reader:{wireRun:async spans=>{
      if(spans[0]===palette)return Uint8Array.of(0);
      requests.push(spans.map(v=>v.offset-2));return new Promise(r=>release=()=>r(new Uint8Array(sizes(spans))));
    }},onInstall(){},onError:e=>errors.push(e),now:()=>1});
  s.request('a');await tick();wanted=[1];s.request('b');release();await tick();
  assert.deepEqual(runs,[[0,1,2]]);discard([0,2]);receive({id:1,fields:[],strides:[]});s.drain();
  wanted=[2];s.request('c');await tick();release();await tick();
  assert.deepEqual(views,[[0,1,2],[1],[2]]);assert.deepEqual(requests,[[0,1,2],[2]]);
  assert.deepEqual(stages,[1]);assert.deepEqual(errors,[]);s.dispose();
});
