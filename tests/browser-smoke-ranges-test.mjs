import assert from 'node:assert/strict';
import test from 'node:test';
import {assertPackTransfers} from './browser-smoke-ranges.mjs';

const span=(offset,id)=>({offset,length:10,raw_length:40,id});
const manifest={format:'njupt-twin/2',pack:'twin.pack',eager:span(0),palette:span(10),
  chunks:[span(20,'a'),span(30,'b'),span(40,'c'),span(50,'d')]};
const reply=([lo,hi])=>({path:'/data/twin.pack',status:206,range:`bytes ${lo}-${hi}/60`,
  length:hi-lo+1,encoding:'identity'});
const receipt=(details=[[50,59],[20,39]],loaded_chunks=['b','d'],detail_releases=[])=>{
  const ranges=[[0,9],[10,19],...details];
  return {ranges,loaded_chunks,detail_releases,first_frame_range_count:1,network:[...ranges].reverse().map(reply)};
};
const verify=r=>assertPackTransfers(manifest,r);

test('merged, out-of-order and unused prefetched detail are valid',()=>{
  const r=receipt();
  r.network.push(reply([40,49])); // only headers observed before the sample stops
  assert.equal(verify(r),10);
});
test('an evicted or discarded detail can be downloaded again only after release',()=>{
  assert.equal(verify(receipt([[20,39],[20,29]],['a','a'],[['a',3]])),10);
  assert.throws(()=>verify(receipt([[20,39],[20,29]],['a'])),/without release/);
  assert.throws(()=>verify(receipt([[20,39],[20,29]],['a'],[['a',4]])),/without release/);
  assert.throws(()=>verify(receipt([[20,39],[20,39]],['a'],[['a',3]])),/without release: b/);
});
test('reject missing, partial, split and unknown installed chunks',()=>{
  assert.throws(()=>verify(receipt(undefined,['c'])),/without a complete 206/);
  assert.throws(()=>verify(receipt([[20,24],[25,29]],['a'])),/whole detail spans/);
  assert.throws(()=>verify(receipt(undefined,['missing'])),/without a complete 206/);
  assert.throws(()=>verify(receipt(undefined,['b','b'])),/without a complete 206/);
});
test('a consumed span requires a real matching unencoded 206 with valid wire length',()=>{
  for(const [change,error] of [
    [{status:200},/206/],[{encoding:'gzip'},/identity/],[{length:1},/Content-Length/],
    [{range:'bytes 20-39/61'},/outside the pack/],
  ]){
    const r=receipt();Object.assign(r.network[0],change);assert.throws(()=>verify(r),error);
  }
  const r=receipt();r.network.shift();assert.throws(()=>verify(r),/Missing matching 206/);
});
test('reject unexpected bootstrap and spurious release credit',()=>{
  const tooEarly=receipt();tooEarly.first_frame_range_count=2;assert.throws(()=>verify(tooEarly));
  const repeatedEager=receipt();repeatedEager.network.push(reply([0,9]));assert.throws(()=>verify(repeatedEager),/exactly one response/);
  const r=receipt();r.ranges[0]=[0,19];assert.throws(()=>verify(r));
  assert.throws(()=>verify(receipt(undefined,['b'],[['c',3]])),/without a downloaded detail lease/);
});
