import assert from 'node:assert/strict';
import test from 'node:test';
import {detailStream} from '../web/detail-stream.mjs';
const flush=async()=>{for(let i=0;i<12;i++)await Promise.resolve();};
function rig(){
  let time=0,item,fail,notify,error,done=false,blockedPalette;
  const calls=[],palette={offset:0,length:4};
  const channel={dispose(){done=true;},subscribe(i,e){item=i;fail=e;},ack:id=>calls.push(['ack',id]),
    palette:()=>new Promise(r=>{blockedPalette=r;}),
    run(ids,bytes){calls.push('run');assert.deepEqual(ids,[0]);assert.equal(bytes.length,5);
      notify=()=>item({id:0,header:'{}',fields:[new Uint8Array(48*18000),...Array.from({length:4},()=>new Uint8Array(0))],
        strides:[48,4,48,44,36]});}};
  const stream=detailStream({viewer:{needed:()=>[0],begin_detail:()=>calls.push('begin'),
    write_detail:(kind,offset,part)=>{calls.push([kind,offset,part.length]);time+=8;},
    finish_detail:()=>calls.push('finish')},reader:{wireRun:async ([s])=>{calls.push(s===palette?'wire palette':'wire run');return new Uint8Array(s.length);}},
    manifest:{palette,chunks:[{length:5,offset:4}]}, channel, onInstall:id=>calls.push(id),onError:e=>{error=e;},now:()=>time});
  return {stream,calls,send:()=>notify(),error:()=>error,disposed:()=>done,fail:e=>fail(e),ready:()=>blockedPalette()};
}
test('palette handshake precedes detail; partial writes cannot hide a coarse shell',async()=>{
  const r=rig();r.stream.request('cam');await flush();
  assert.deepEqual(r.calls,['wire palette']);
  r.ready();await flush();r.send();r.stream.drain();assert.ok(!r.calls.includes('finish'));
  for(let i=0;i<12;i++){r.stream.request('cam');r.stream.drain();}
  const parts=r.calls.filter(p=>Array.isArray(p)&&typeof p[0]==='number');
  assert.ok(parts.every(([k,off,n])=>k===0 && off%48===0 && n%48===0 && n<=256*1024));
  assert.equal(parts.reduce((n,p)=>n+p[2],0),48*18000);
  assert.equal(r.calls.filter(k=>k==='run').length,1);
  assert.deepEqual(r.calls.slice(-3),['finish',0,['ack',0]]);assert.equal(r.error(),undefined);
  r.stream.dispose();assert.ok(r.disposed());
});
test('worker failure is terminal and never uploads or marks tile loaded',async()=>{
  const r=rig();r.stream.request('cam');await flush();r.fail('invalid NJTS');
  r.ready();await flush();r.stream.drain();assert.ok(r.disposed());assert.match(r.error(),/NJTS/);assert.deepEqual(r.calls,['wire palette']);
});
test('dispose before the first palette or while it is pending stops the same eager worker',async()=>{
  const a=rig();a.stream.dispose();a.stream.request('cam');assert.ok(a.disposed());assert.deepEqual(a.calls,[]);
  const b=rig();b.stream.request('cam');await flush();b.stream.dispose();b.ready();await flush();
  assert.deepEqual(b.calls,['wire palette']);assert.ok(b.disposed());
});
test('an unexpected duplicate detail reply is terminal',async()=>{
  const r=rig();r.stream.request('cam');await flush();r.ready();await flush();r.send();r.send();r.stream.drain();
  assert.match(r.error(),/repeated/);assert.ok(!r.calls.includes('finish'));
});
test('camera changes discard stale HTTP results but commit every packet already baked in order',async()=>{
  const palette={length:4},chunk={offset:4,length:7};
  let resolveWire,item,latest=[],requests=0,runs=0,acks=[];
  const installed=[],released=[];
  const channel={dispose(){},subscribe(fn){item=fn;},palette:async()=>{},ack:id=>acks.push(id),run(){runs++;}};
  const stream=detailStream({viewer:{needed:()=>latest,begin_detail:id=>installed.push(['begin',id]),finish_detail:()=>installed.push(['finish'])},
    reader:{wireRun:async([s])=>{if(s===palette)return new Uint8Array(4);requests++;return new Promise(r=>resolveWire=()=>r(new Uint8Array(7)));}},
    manifest:{palette,chunks:[chunk]},channel,onInstall:id=>installed.push(id),onRelease:id=>released.push(id),onError:e=>assert.fail(e),now:()=>0});
  const marks=()=>performance.getEntriesByName('twinview:detail-obsolete');
  const before=marks().length;
  latest=[0];stream.request('a');await flush();assert.equal(requests,1);
  latest=[];stream.request('b');resolveWire();await flush();assert.equal(runs,0);assert.deepEqual(released,[0]);
  latest=[0];stream.request('c');await flush();assert.equal(requests,2);resolveWire();await flush();
  assert.equal(runs,1);
  assert.deepEqual(marks().slice(before).map(m=>m.detail),[{ids:[0],fromCameraVersion:1,toCameraVersion:2}]);
  latest=[];stream.request('d');
  item({id:0,header:'{}',fields:Array.from({length:5},()=>new Uint8Array()),strides:[48,4,48,44,36]});
  stream.drain();assert.deepEqual(installed,[['begin',0],['finish'],0]);assert.deepEqual(acks,[0]);assert.equal(marks().length,before+1);assert.deepEqual(released,[0]);stream.dispose();
});
test('a held gesture defers uploads and the acks behind them until the hand lets go',async()=>{
  let held=true,item;const calls=[],palette={offset:0,length:4};
  const channel={dispose(){},subscribe(i){item=i;},palette:async()=>{},ack:id=>calls.push(['ack',id]),run(){calls.push('run');}};
  const stream=detailStream({viewer:{needed:()=>[0],begin_detail:()=>calls.push('begin'),write_detail:()=>calls.push('write'),
    finish_detail:()=>calls.push('finish')},reader:{wireRun:async ([s])=>new Uint8Array(s.length)},
    manifest:{palette,chunks:[{length:5,offset:4}]},channel,onInstall:()=>{},onError:e=>{throw Error(e);},now:()=>0,engaged:()=>held});
  stream.request('cam');await flush();
  item({id:0,header:'{}',fields:[new Uint8Array(48),...Array.from({length:4},()=>new Uint8Array(0))],strides:[48,4,48,44,36]});
  for(let i=0;i<5;i++)stream.drain();
  assert.deepEqual(calls,['run']);
  held=false;stream.drain();
  assert.deepEqual(calls,['run','begin','write','finish',['ack',0]]);
});
