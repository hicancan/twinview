import {Worker} from 'node:worker_threads';
import {deflateRawSync} from 'node:zlib';
import {setTimeout as sleep} from 'node:timers/promises';
import test from 'node:test';
import assert from 'node:assert/strict';
import {geometryChannel} from '../web/detail-stream.mjs';

const wasm = new WebAssembly.Module(Uint8Array.of(0,97,115,109,1,0,0,0));
const bytes=key=>{const value=new Uint8Array(4096).fill(key);value.set([78,74,84,83]);return value;};
function setup() {
  const worker=new Worker(new URL('./fixtures/eager-worker.mjs',import.meta.url));
  let stopped=false;
  const proxy={
    terminate(){stopped=true;void worker.terminate();},
    postMessage:(m,x)=>worker.postMessage(m,x),
    set onerror(fn){worker.on('error',e=>fn({message:e.message}));},
    set onmessageerror(fn){worker.on('messageerror',fn);},
    set onmessage(fn){worker.on('message',m=>fn({data:m}));},
  };
  const slices=[1,2,3,4,5].map(i=>Uint8Array.from(deflateRawSync(bytes(i))));
  let pos=0;const [eager,palette,...chunks]=slices.map(b=>{
    const s={offset:pos,length:b.length,raw_length:4096};pos+=b.length;return s;
  });
  return {channel:geometryChannel(proxy),slices,raw:JSON.stringify({eager,palette,chunks}),stopped:()=>stopped};
}
test('a real Worker inflates the only eager input, transfers all 11 fields, and retains the baker for the palette and bounded detail stream',{timeout:8000},async t=>{
  const {channel,slices,raw}=setup();t.after(()=>channel.dispose());await channel.bind(wasm);
  const start=channel.eager(raw,slices[0]);assert.equal(slices[0].byteLength,0);
  const first=await start;assert.equal(first.fields.length,11);
  assert.deepEqual(first.fields[10],bytes(1));assert.ok(JSON.parse(first.header).threadId>0);
  let received=[],failure;channel.subscribe(d=>received.push(d),e=>{failure=e;});await channel.palette(slices[1]);
  assert.equal(slices[1].byteLength,0);
  const [,,...tiles]=slices,wire=Uint8Array.from(Buffer.concat(tiles));
  channel.run([0,1,2],wire);assert.equal(wire.byteLength,0);
  while(received.length<2&&!failure)await sleep(3);
  await sleep(25);assert.deepEqual(received.map(d=>d.id),[0,1]);
  channel.ack(0);
  while(received.length<3&&!failure)await sleep(3);
  assert.equal(failure,undefined);assert.deepEqual(received[2].fields[0],bytes(5));
  assert.equal(JSON.parse(received[2].header).threadId,JSON.parse(first.header).threadId);
  channel.ack(1);channel.ack(2);
  // An already-baked tile cannot be submitted again; duplicate credits or
  // uncommitted gaps would desynchronize the producer's building roof state.
  channel.run([1],tiles[1]);while(!failure)await sleep(3);
  assert.match(String(failure),/repeated/);
});
test('invalid compressed eager fails in the worker before presentation and closes the channel',{timeout:4000},async()=>{
  const s=setup();try{
    await s.channel.bind(wasm);
    await assert.rejects(s.channel.eager(s.raw,Uint8Array.of(1,2,3)),/解压/);
    await assert.rejects(s.channel.palette(s.slices[1]),/解压/);
    assert.ok(s.stopped());
  } finally {s.channel.dispose();}
});
test('disposing mid-handshake rejects the pending promise and ignores later messages',async()=>{
  const s=setup();const pending=s.channel.bind(wasm);s.channel.dispose();
  await assert.rejects(pending,/disposed/);assert.ok(s.stopped());
});
