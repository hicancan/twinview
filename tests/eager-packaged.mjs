// node tests/eager-packaged.mjs <installed twinview package dir> <scene dir>
// Run against an actual npm consumer installation, not generated test geometry.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {Worker} from 'node:worker_threads';
import {createHash} from 'node:crypto';
const [, ,pkg,data]=process.argv;
if(!pkg||!data)throw Error('Usage: node tests/eager-packaged.mjs PKG DATA');
const lib=file=>pathToFileURL(path.resolve(pkg,file)).href;
const {geometryChannel}=await import(lib('detail-stream.mjs'));
const {eagerReceiver}=await import(lib('loader.mjs'));
const raw=await fs.readFile(path.join(data,'manifest.json'),'utf8'), m=JSON.parse(raw);
const pack=await fs.open(path.join(data,'twin.pack'));
async function read(s) {
  const b=new Uint8Array(s.length);
  const {bytesRead}=await pack.read(b,0,b.length,s.offset);assert.equal(bytesRead,b.length);return b;
}
const digest=b=>createHash('sha256').update(b).digest('hex');
const hashes=m=>[digest(m.header),...Array.from(m.fields,digest)];
let baseline;
try {
  for(const variant of ['webgpu-only','dual']) {
    const wasm=await import(lib('pkg/'+variant+'/twinview.js'));
    await wasm.default({module_or_path:await fs.readFile(path.join(pkg,'pkg',variant,'twinview_bg.wasm'))});
    const worker=new Worker(new URL('./fixtures/eager-wasm-worker.mjs',import.meta.url),
      {workerData:{entry:lib('bake-'+variant+'.worker.mjs')}});
    const channel=geometryChannel({
      terminate:()=>{void worker.terminate();}, postMessage:(msg,xfer)=>worker.postMessage(msg,xfer),
      set onmessage(f){worker.on('message',data=>f({data}));},
      set onerror(f){worker.on('error',e=>f({message:e.message}));},set onmessageerror(f){worker.on('messageerror',f);},
    });
    try {
      await channel.bind(wasm.compiledModule());
      const wire=await read(m.eager), eager=await channel.eager(raw,wire);
      assert.equal(wire.length,0);
      const receiver=await eagerReceiver(wasm,raw,eager);receiver.free();
      const p=await read(m.palette);await channel.palette(p);assert.equal(p.length,0);
      const detail=new Promise((r,j)=>channel.subscribe(r,j));
      const tile=await read(m.chunks[0]);channel.run([0],tile);assert.equal(tile.length,0);
      const d=await detail;channel.ack(d.id);
      assert.equal(d.id,0);assert.equal(d.fields.length,5);
      const result={eagerHash:hashes(eager),detailHash:hashes(d)};
      if(baseline)assert.deepEqual(result,baseline,'packed variants must exchange identical fields');else baseline=result;
      console.log(JSON.stringify({variant,eagerFields:eager.fields.length,detailFields:d.fields.length,
        eagerBytes:eager.fields.reduce((n,a)=>n+a.length,0),detailId:d.id,...result}));
    } finally {channel.dispose();}
  }
} finally {await pack.close();}
