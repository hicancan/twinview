// Adapt the browser Worker entrypoint without replacing the real glue or bake.
import {parentPort,workerData} from 'node:worker_threads';
globalThis.self={
  postMessage:(message,transfer)=>parentPort.postMessage(message,transfer),
  set onmessage(callback){parentPort.on('message',data=>callback({data}));},
  close:()=>parentPort.close(),
};
await import(workerData.entry);
