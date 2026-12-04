import test from 'node:test';
import assert from 'node:assert/strict';
import {detailStream} from '../web/detail-stream.mjs';
import {runBaker} from '../web/bake-thread.mjs';
import {preparedCost,residencyPool} from '../web/stream-residency.mjs';

const tick=()=>new Promise(r=>setImmediate(r));
const fields=(v=48)=>[new Uint8Array(v),new Uint8Array(4),new Uint8Array(0),new Uint8Array(44),new Uint8Array(36)];
const palette={offset:1,length:1,raw_length:32};
const manifest={eager:{offset:0,length:1,raw_length:32},palette,
  chunks:Array.from({length:4},(_,i)=>({offset:2+i,length:1,raw_length:32}))};

test('admission budgets cover GPU bytes including empty buffers and expanded CPU pick records',()=>{
  assert.deepEqual(preparedCost(fields()),{cpuBytes:152,gpuBytes:56});
  const p=residencyPool({cpuBytes:304,gpuBytes:112}), cost=preparedCost(fields());
  p.view([0,1,2]);p.put(0,cost);p.put(1,cost);
  assert.equal(p.plan(2,cost),null,'do not discard better visible tiles');
  p.view([2,1]);assert.deepEqual(p.plan(2,cost),[0],'offscreen loses to visible');
  p.evict(0);p.put(2,cost);
  assert.deepEqual(p.stats(),{residentCount:2,cpuBytes:304,gpuBytes:112,evictions:1,rejected:0});
  assert.equal(p.plan(2,preparedCost(fields(192))),null);
});
test('the renderer reopens a coarse shell on budget eviction, then fetches its detail on return',async()=>{
  let targets=[0],send,partial=null,hold=false;
  const installed=new Set(),requests=[],events=[],errors=[];
  const viewer={stream_targets:()=>targets,begin_detail(id){partial=id;events.push(['begin',id]);},
    finish_detail(){installed.add(partial);events.push(['finish',partial]);partial=null;},
    write_detail(){},cancel_detail(){partial=null;},
    evict_detail(id){assert.ok(installed.delete(id));events.push(['evict',id]);}};
  const channel={subscribe(fn){send=fn;},palette:async()=>{},run(ids){requests.push([...ids]);},
    ack:id=>events.push(['ack',id]),hold(){},dispose(){}};
  const stream=detailStream({viewer,reader:{wireRun:async spans=>new Uint8Array(spans.length)},manifest,channel,
    now:()=>0,engaged:()=>hold,onError:e=>errors.push(e),onInstall(){},residencyBudget:{cpuBytes:152,gpuBytes:56}});
  const sendPacket=id=>send({id,fields:fields(),strides:[48,4,48,44,36]});
  stream.request('gate');await tick();sendPacket(0);stream.drain();assert.deepEqual([...installed],[0]);
  targets=[1];stream.request('library');await tick();sendPacket(1);
  hold=true;stream.drain();assert.deepEqual([...installed],[0],'eviction must also yield to input');
  hold=false;stream.drain();assert.deepEqual([...installed],[1]);
  targets=[0];stream.request('gate');await tick();sendPacket(0);stream.drain();
  assert.deepEqual(requests,[[0],[1],[0]]);assert.deepEqual([...installed],[0]);
  assert.deepEqual(events,[['begin',0],['finish',0],['ack',0],['evict',0],['begin',1],
    ['finish',1],['ack',1],['evict',1],['begin',0],['finish',0],['ack',0]]);
  assert.deepEqual(stream.residency(),{residentCount:1,cpuBytes:152,gpuBytes:56,evictions:2,rejected:0,wireReservedBytes:0,inflightRequests:0,
    preparedPackets:0,preparedTransferBytes:0,stagingCpuBytes:0,stagingGpuBytes:0});
  assert.deepEqual(errors,[]);
});
test('reject oversized tiles without a fetch loop and cancel obsolete partial uploads in producer order',async()=>{
  let targets=[0],send,paused=false,partial=null;
  const trace=[],requests=[];
  const viewer={stream_targets:()=>targets,evict_detail(){assert.fail('nothing resident');},
    begin_detail(id){trace.push(['begin',id]);partial=id;paused=true;},write_detail(){},
    finish_detail(){assert.fail('no detail should commit');},cancel_detail(){trace.push(['cancel',partial]);partial=null;}};
  const channel={subscribe(fn){send=fn;},palette:async()=>{},run:ids=>requests.push(ids),
    ack:id=>trace.push(['ack',id]),dispose(){}};
  const stream=detailStream({viewer,reader:{wireRun:async spans=>new Uint8Array(spans.length)},manifest,channel,
    now:()=>0,pending:()=>paused,onError:e=>assert.fail(e),onInstall(){},residencyBudget:{cpuBytes:152,gpuBytes:56}});
  stream.request('view');await tick();send({id:0,fields:fields(96),strides:[48,4,48,44,36]});stream.drain();
  stream.request('same');stream.drain();await tick();assert.deepEqual(requests,[[0]]);
  assert.equal(stream.residency().rejected,1);
  targets=[1];stream.request('next');await tick();send({id:1,fields:fields(),strides:[48,4,48,44,36]});stream.drain();
  assert.deepEqual(trace,[['ack',0],['begin',1]]);
  assert.equal(stream.residency().stagingCpuBytes,152);
  assert.equal(stream.residency().preparedTransferBytes,132);
  targets=[];stream.request('elsewhere');paused=false;stream.drain();
  assert.deepEqual(trace,[['ack',0],['begin',1],['cancel',1],['ack',1]]);
  assert.equal(stream.residency().wireReservedBytes,0);
});
test('stateless geometry worker accepts the same chunk after ordered acknowledgments',async()=>{
  const baked=[],sent=[];
  const packet=()=>({header:()=>'{}',strides:()=>[1],take:()=>Uint8Array.of(1),free(){}});
  class Baker {
    set_palette(){}
    prepare_eager(){return packet();}
    stream_bake(id){baked.push(id);return packet();}
  }
  const port={postMessage:m=>sent.push(m),close:()=>assert.fail('worker closed')};
  runBaker(()=>{},Baker,port,async wire=>wire);
  const post=(kind,args={})=>port.onmessage({data:{kind,...args}});
  post('bind');post('eager',{raw:JSON.stringify(manifest),bytes:Uint8Array.of(0)});
  await tick();post('palette',{bytes:Uint8Array.of(1)});await tick();
  post('view',{ids:[2]});post('run',{ids:[2],bytes:Uint8Array.of(2)});await tick();post('ack',{id:2});
  post('view',{ids:[3]});post('view',{ids:[2]});
  post('run',{ids:[2],bytes:Uint8Array.of(2)});await tick();post('ack',{id:2});
  assert.deepEqual(baked,[2,2]);assert.equal(sent.filter(m=>m.kind==='detail').length,2);
});

test('measured LOD downgrades with spare capacity and does not spend a missed hard deadline',async()=>{
  let wanted=[0],drop=[],send;
  const actions=[];
  const viewer={stream_targets:()=>wanted,stream_lod_drop:()=>drop,cancel_detail(){},
    begin_detail(){actions.push('begin');},write_detail(){},finish_detail(){actions.push('finish');},
    evict_detail(id){actions.push('coarse:'+id);}};
  const channel={subscribe(fn){send=fn;},palette:async()=>{},run(){},
    ack:id=>actions.push('ack:'+id),dispose(){}};
  const stream=detailStream({viewer,reader:{wireRun:async spans=>new Uint8Array(spans.length)},
    manifest,channel,now:()=>6,onError:e=>assert.fail(e),onInstall(){}});
  stream.request('near');await tick();
  send({id:0,fields:fields(),strides:[48,4,48,44,36]});
  stream.drain(0,5);assert.deepEqual(actions,[]);
  stream.drain(0,10);assert.deepEqual(actions,['begin','finish','ack:0']);
  wanted=[];drop=[0];stream.request('far');
  stream.drain(0,5);assert.equal(stream.residency().residentCount,1);
  stream.drain(0,10);assert.deepEqual(actions,['begin','finish','ack:0','coarse:0']);
  assert.equal(stream.residency().residentCount,0);
});
