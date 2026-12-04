import assert from 'node:assert/strict';
import {packSpans} from '../web/pack.mjs';

const end=span=>span.offset+span.length-1;
const key=(lo,hi)=>lo+'-'+hi;

export function assertPackTransfers(manifest,{ranges,loaded_chunks,detail_releases,network,first_frame_range_count}){
  const {size}=packSpans(manifest);
  // Bootstrap is not scheduled, and stays eager-only at the first presentation.
  assert.equal(first_frame_range_count,1);
  assert.deepEqual(ranges.slice(0,2),[manifest.eager,manifest.palette].map(s=>[s.offset,end(s)]));
  const chunks=new Map(manifest.chunks.map(c=>[c.id,c]));
  const byOffset=new Map(manifest.chunks.map(c=>[c.offset,c]));
  const wire=new Map();
  for(const p of network.filter(r=>r.path.endsWith('.pack'))){
    assert.equal(p.status,206);
    assert.equal(p.encoding,'identity');
    const match=/^bytes (\d+)-(\d+)\/(\d+)$/.exec(p.range);
    assert.ok(match,'Missing or malformed Content-Range: '+p.range);
    const [,lo,hi,total]=match.map(Number);
    assert.ok(Number.isSafeInteger(lo)&&Number.isSafeInteger(hi)&&lo<=hi&&hi<size&&total===size,
      'Content-Range outside the pack: '+p.range);
    assert.equal(p.length,hi-lo+1,'Content-Length disagrees with Content-Range');
    const k=key(lo,hi);
    wire.set(k,(wire.get(k)??0)+1);
  }
  const releases=new Map(), downloaded=new Map(), installs=new Map();
  assert.ok(Array.isArray(detail_releases),'Missing detail release trace');
  for(const [id,next] of detail_releases){
    assert.ok(chunks.has(id)&&Number.isInteger(next)&&next>=3&&next<=ranges.length,'Invalid detail release');
    const at=releases.get(next)??[];
    at.push(id);releases.set(next,at);
  }
  const leased=new Set();
  for(const [index,[lo,hi]] of ranges.entries()){
    const k=key(lo,hi),count=wire.get(k)??0;
    // CDP reports headers before the page finishes consuming a body. There
    // may be additional responses still in flight when the bench stops.
    if(index<2)assert.equal(count,1,'Bootstrap span must have exactly one response: '+k);
    assert.ok(count>0,'Missing matching 206 for consumed bytes '+k);
    wire.set(k,count-1);
    if(index<2)continue;
    let offset=lo;
    while(offset<=hi){
      const c=byOffset.get(offset);
      assert.ok(c&&end(c)<=hi,'206 does not cover whole detail spans: '+k);
      assert.ok(!leased.has(c.id),'Repeated detail download without release: '+c.id+' in '+k);
      leased.add(c.id);
      downloaded.set(c.id,(downloaded.get(c.id)??0)+1);
      offset=end(c)+1;
    }
    for(const id of releases.get(index+1)??[]){
      assert.ok(leased.delete(id),'Release without a downloaded detail lease: '+id);
    }
  }
  for(const id of loaded_chunks){
    const n=(installs.get(id)??0)+1;
    assert.ok(n<=(downloaded.get(id)??0),'Installed detail without a complete 206: '+id);
    installs.set(id,n);
  }
  return manifest.eager.length;
}
