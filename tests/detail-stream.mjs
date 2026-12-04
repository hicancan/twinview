import assert from 'node:assert/strict';
import test from 'node:test';
import {detailStream} from '../web/detail-stream.mjs';
const flush=async()=>{for(let i=0;i<12;i++)await Promise.resolve();};
function rig(){
  let time=0, calls=[],worker,notify,error,done=false;
  const stream=detailStream({viewer:{needed:()=>[0],begin_detail:()=>calls.push('begin'),
    write_detail:(kind,offset,part)=>{calls.push([kind,offset,part.length]);time+=3;},
    finish_detail:()=>calls.push('finish')},reader:{read:async()=>new Uint8Array(4),
    wireRun:async()=>new Uint8Array(5)},manifest:{palette:{},chunks:[{length:5,offset:4}]},
    beginWorker:()=>worker={terminate(){done=true;},postMessage(m,transfers){calls.push(m.kind);
      if(m.kind==='run'){assert.equal(m.bytes.buffer,transfers[0]);notify=()=>worker.onmessage({data:{id:0,
        header:'{}',fields:[new Uint8Array(48*18000),...Array.from({length:4},()=>new Uint8Array(0))],
        strides:[48,4,48,44,36]}});}}}, onInstall:id=>calls.push(id),onError:e=>{error=e;},now:()=>time});
  return {stream,calls,send:()=>notify(),error:()=>error,disposed:()=>done,getWorker:()=>worker};
}
test('worker transfer uses bounded aligned slices; no coarse shell is hidden until finish',async()=>{
  const r=rig();r.stream.request('cam');await flush();r.send();
  r.stream.drain();assert.ok(!r.calls.includes('finish'));
  for(let i=0;i<12;i++){r.stream.request('cam');r.stream.drain();}
  const parts=r.calls.filter(Array.isArray);
  assert.ok(parts.every(([k,off,n])=>k===0 && off%48===0 && n%48===0 && n<=256*1024));
  assert.equal(parts.reduce((n,p)=>n+p[2],0),48*18000);
  assert.equal(r.calls.filter(k=>k==='run').length,1);
  assert.deepEqual(r.calls.slice(-3),['finish',0,'ack']);assert.equal(r.error(),undefined);
  r.stream.dispose();assert.ok(r.disposed());
});
test('worker failure is terminal and never uploads or marks tile loaded',async()=>{
  const r=rig();r.stream.request('cam');await flush();r.getWorker().onmessage({data:{error:'invalid NJTS'}});
  r.stream.drain();assert.ok(r.disposed());assert.match(r.error(),/NJTS/);assert.ok(!r.calls.includes('finish'));
});
