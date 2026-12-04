// Streaming budgets are for detail geometry only. Eager ground, coarse
// envelopes, render targets and driver/runtime overhead are outside this pool.
export const DETAIL_BUDGET = Object.freeze({cpuBytes:64*1024*1024,gpuBytes:48*1024*1024});
const LIMIT = 256*1024*1024;

export function preparedCost(fields) {
  let cpuBytes=0,gpuBytes=0;
  for(const [i,part] of fields.entries()){
    const n=part.byteLength;
    if(!Number.isSafeInteger(n)||n<0||n>LIMIT)throw Error('Invalid detail residency cost');
    // GPU reserves three buffers before upload, including empty 4 byte ones.
    if(i<3)gpuBytes+=Math.max(4,n);
    // CPU PickMesh is not layout-identical to its 44 byte wire record.
    // Reserve a conservatively rounded 64 bytes per record.
    cpuBytes+=i===3?64*(n/44):n;
  }
  return {cpuBytes,gpuBytes};
}

export function residencyPool(budget=DETAIL_BUDGET) {
  const residents=new Map();
  let cpuBytes=0,gpuBytes=0,evictions=0,rejected=0,age=0;
  const rank=new Map();
  const fits=cost=>cost.cpuBytes<=budget.cpuBytes && cost.gpuBytes<=budget.gpuBytes;
  const order=id=>rank.get(id) ?? Infinity;
  function plan(id,cost) {
    if(!rank.has(id)||!fits(cost))return null;
    let cpu=cpuBytes,gpu=gpuBytes;
    if(fits({cpuBytes:cpu+cost.cpuBytes,gpuBytes:gpu+cost.gpuBytes}))return [];
    // Only sacrifice worse-ranked residents; an invisible tile is always
    // worse. Within the same rank, particularly offscreen, evict oldest first.
    const entries=[...residents.entries()].filter(([other])=>order(other)>order(id))
      .sort(([a,pa],[b,pb])=> {
        const first=order(a),second=order(b);
        return first===second?pa.age-pb.age:second-first;
      });
    const victims=[];
    for(const [other,cell] of entries){
      victims.push(other);cpu-=cell.cpuBytes;gpu-=cell.gpuBytes;
      if(fits({cpuBytes:cpu+cost.cpuBytes,gpuBytes:gpu+cost.gpuBytes}))return victims;
    }
    return null;
  }
  return {
    view(ids){rank.clear();for(const [i,id] of ids.entries())rank.set(id,i);},
    plan,
    has:id=>residents.has(id),
    put(id,cost){
      if(residents.has(id)||!fits({cpuBytes:cpuBytes+cost.cpuBytes,gpuBytes:gpuBytes+cost.gpuBytes}))
        throw Error('Detail install exceeds residency budget');
      residents.set(id,{...cost,age:age++});cpuBytes+=cost.cpuBytes;gpuBytes+=cost.gpuBytes;
    },
    evict(id) {
      const prev=residents.get(id);if(!prev)throw Error('Detail eviction needs an installed tile');
      residents.delete(id);cpuBytes-=prev.cpuBytes;gpuBytes-=prev.gpuBytes;evictions++;
    },
    reject(){rejected++;},
    stats(){return {residentCount:residents.size,cpuBytes,gpuBytes,evictions,rejected};},
  };
}
