import test from 'node:test';
import assert from 'node:assert/strict';
import {createRuntime} from '../web/runtime.mjs';
import {utm50} from '../web/camera.mjs';

const origin=[117.004,30.003], requested=[117.0045,30.003], anchor=[117.004503,30.003];
const path=[requested,{position:[117.0047,30.003],heightM:-4,level:0}];
const info={requested,position:anchor,support:{kind:'outdoors'},offsetM:.29,heightM:-4};
const world={entities:[{id:'known',kind:'campus'}],model:{campus:'known',buildings:[],floors:{}},network:{format:'wayfind-graph/2'}};
const physical=(x=0)=>({position:[x,0,1.6],quaternion:[0,0,0,1],fov_v_deg:75,width:720,height:480,center_offset:[0,0]});
function fixture() {
  let now=0, next, bridge, pending=false, foot=[...origin];
  const state={events:[], ready:true, accepted:true, interruptOnNext:false};
  const viewer={
    map_camera:()=>JSON.stringify(physical()),
    map_motion(json) {
      const r=JSON.parse(json), duration=r.duration ?? 100;
      return {duration_ms:()=>duration,free:()=>state.events.push('free'),
        at:t=>JSON.stringify({...r.from,center:r.from.center.map((x,i)=>x+(r.to.center[i]-x)*(t/duration))})};
    },
    configure_walk:()=>{pending=false;return '{"floors":0,"usablePassages":0,"heldPassages":0}';},
    clear_walk:()=>{pending=false; state.events.push('cleared');},
    plan_walk_start(json){
      assert.deepEqual(JSON.parse(json),path);
      state.events.push('planned');
      pending=state.ready;
      return JSON.stringify(pending ? info : null);
    },
    preview_walk_start(json) {
      assert.ok(pending);
      const r=JSON.parse(json);
      assert.notEqual(r.pose.center[0],r.pose.center[1]);
      assert.deepEqual(foot, origin);
      state.events.push('preview');
      return JSON.stringify(physical(1));
    },
    finish_walk_start(json) {
      assert.ok(pending);
      assert.deepEqual(JSON.parse(json).pose.center,anchor);
      state.events.push('finish');
      pending=false;
      if(state.accepted)foot=anchor;
      return state.accepted;
    },
    cancel_walk_start:()=>{assert.ok(pending);pending=false;state.events.push('canceled');},
    walk_weight:()=>1,
    step_walk(json) {
      const {view}=JSON.parse(json);
      state.events.push('physics');
      return JSON.stringify({camera:physical(),pose:{...view.pose,center:foot},
        progress:{phase:foot===anchor?'walking':'idle'},footM:[0,0,0],support:info.support});
    },
    follow_route(json){assert.deepEqual(JSON.parse(json),path);state.events.push('follow');},
    stop_walking(){state.events.push('stopped');},
    set_route_view(){},frame(){},needed:()=>[],
  };
  const runtime=createRuntime({
    canvas:{},viewer,manifest:{origin_easting_northing:utm50(...origin),origin_lonlat:origin,buildings:[],rooms:[],chunks:[]},
    reader:{},transport:{},variant:'dual',backend:'WebGL2',adapter:'fixture',
    camera:{center:origin,zoom:24,pitch:85},
    bindInput(handlers){
      bridge=handlers;
      return {api:{},dispose(){},reset(){},tick(){
        if(state.interruptOnNext) { state.interruptOnNext=false; bridge.interrupt(); }
      }};
    },
    env:{now:()=>now,size:()=>({cssW:600,cssH:400,pxW:720,pxH:480}),hidden:()=>false,
      raf:fn=>{next=fn;return 1;},cancel(){},abort(){},report:e=>assert.fail(e)},
  });
  runtime.initial();
  runtime.start(0);
  runtime.api.setWalkWorld(world);
  return Object.assign(state,{api:runtime.api,advance(dt){next(now+=dt);},foot:()=>[...foot]});
}
test('preview leaves physics untouched; final support arms once before moveend',async()=>{
  const f=fixture(), {api}=f;
  api.on('moveend',()=>f.events.push('moveend'));
  const final=api.startFollowing(path,{duration:100,zoom:24,pitch:85});
  assert.deepEqual(f.foot(),origin);
  f.advance(40); f.advance(20);
  assert.deepEqual(f.events,['planned','preview','preview']);
  assert.throws(()=>api.follow(path),/Finish or cancel/i);
  f.advance(40);
  assert.deepEqual(await final,info);
  assert.deepEqual(f.foot(),anchor);
  assert.ok(f.events.indexOf('finish')<f.events.indexOf('moveend'));
  f.advance(16);
  assert.equal(f.events.filter(v=>v==='finish').length,1);
  api.dispose();
});
test('ordinary follow never relocates and an unavailable start moves no camera',async()=>{
  const f=fixture(), {api}=f;
  api.follow(path);
  f.advance(16);
  assert.deepEqual(f.foot(),origin);
  assert.deepEqual(f.events,['follow','physics']);
  f.ready=false;
  assert.equal(await api.startFollowing(path,{duration:100}),null);
  assert.deepEqual(api.getCenter(),origin);
  assert.deepEqual(f.events,['follow','physics','planned']);
  await assert.rejects(api.startFollowing(path,{center:anchor}),/must not set center/);
  api.dispose();
});
test('gesture at completion, stop, disposal and world changes all cancel safely',async()=>{
  for(const mode of ['gesture','stop','replace world','clear','dispose']) {
    const f=fixture(),{api}=f;
    const final=api.startFollowing(path,{duration:100});
    f.advance(30);
    if(mode==='gesture'){f.interruptOnNext=true;f.advance(70);}
    if(mode==='stop')api.stopWalking();
    if(mode==='replace world')api.setWalkWorld(world);
    if(mode==='clear')api.setWalkWorld(null);
    if(mode==='dispose')api.dispose();
    assert.equal(await final,null,mode);
    assert.deepEqual(f.foot(),origin,mode);
    assert.ok(!f.events.includes('finish'),mode);
    if(mode!=='dispose')api.dispose();
  }
});
test('instant landing and revalidation denial leave a single truthful result',async()=>{
  for(const accept of [false,true]) {
    const f=fixture(),{api}=f;
    f.accepted=accept;
    const final=api.startFollowing(path,{duration:0,zoom:24,pitch:85});
    assert.deepEqual(await final,accept ? info : null);
    f.advance(16);
    assert.equal(f.events.filter(v=>v==='finish').length,1);
    assert.deepEqual(api.getCenter(),accept ? anchor : origin);
    assert.deepEqual(f.foot(),accept?anchor:origin);
    api.dispose();
  }
});
