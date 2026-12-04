// Node Worker adapter exercising the browser protocol across an actual thread.
// The small fake baker isolates transport and ordering from graphics/device code.
import {parentPort,threadId} from 'node:worker_threads';
import assert from 'node:assert/strict';
import {runBaker} from '../../web/bake-thread.mjs';

const port = {
  set onmessage(fn){parentPort.on('message',m=>fn({data:m}));},
  postMessage(m,transfer){parentPort.postMessage(m,transfer);},
  close(){parentPort.close();},
};
function packet(kind,bytes,id) {
  const fields=Array.from({length:kind==='eager'?11:5},()=>new Uint8Array(0));
  fields[kind==='eager'?10:0]=bytes.slice();
  return {header:()=>JSON.stringify({kind,threadId,id}),
    strides:()=>Uint32Array.from(fields,()=>1),
    take:i=>fields[i],free:()=>{}};
}
class Baker {
  constructor(raw,bytes){
    assert.equal(arguments.length,2);assert.equal(typeof raw,'string');this.eager=bytes;
    assert.ok(threadId>0);assert.equal(bytes[4],1);this.prepared=false;
  }
  prepare_eager(){assert.equal(this.prepared,false);this.prepared=true;return packet('eager',this.eager);}
  set_palette(p){assert.ok(this.prepared);assert.equal(p[4],2);this.ready=true;}
  bake(id,bytes){assert.ok(this.ready);assert.equal(bytes[4],3+id);return packet('detail',bytes,id);}
}
function initSync({module}){assert.ok(module instanceof WebAssembly.Module);new WebAssembly.Instance(module);}
runBaker(initSync,Baker,port);
