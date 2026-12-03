import assert from 'node:assert/strict';
import test from 'node:test';
import {labelVisibility} from '../web/visibility.mjs';

test('visible coalesces synchronous batches and resolves ordered booleans asynchronously', async () => {
  const calls=[];
  let result;
  const probe = labelVisibility({
    begin_visibility(p) {calls.push([...p]); return 0;},
    poll_visibility() {return result;},
  }, [682095.93,3554259.068]);
  const p = (h)=>[118.93,32.11,h];
  const a=probe.visible([p(-14),p(16)]), b=probe.visible([p(3)]);
  assert.equal(calls.length,0);
  await new Promise(queueMicrotask);
  assert.equal(calls.length,1);
  assert.equal(calls[0].length,9);
  assert.deepEqual(calls[0].filter((_,i)=>i%3===2),[-14,16,3]);
  probe.tick();
  result=new Uint8Array([0,1,0]);
  probe.tick();
  assert.deepEqual(await a,[false,true]);
  assert.deepEqual(await b,[false]);
  assert.deepEqual(await probe.visible([]),[]);
  await assert.rejects(probe.visible([[0,1]]),TypeError);
  await assert.rejects(probe.visible(Array(4097)),RangeError);
});

test('visibility rejects a pending batch when its viewer detaches', async () => {
  const probe=labelVisibility({begin_visibility:()=>0,poll_visibility:()=>null}, [0,0]);
  const promise=probe.visible([[118.93,32.11,0]]);
  await new Promise(queueMicrotask);
  probe.dispose();
  await assert.rejects(promise,/disposed/);
});
