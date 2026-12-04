import test from 'node:test';
import assert from 'node:assert/strict';
import {createRuntime} from '../web/runtime.mjs';
import {utm50} from '../web/camera.mjs';

test('opt-in walking draws one camera and consumes each H2 transform once',()=>{
  let now=1, scheduled, bridge, delivered=0, world=false;
  const draws=[], accepted=[], state=[], initial=[117.004,30.003], origin=utm50(...initial);
  const physical=(fov)=>({position:[3,4,1.6],quaternion:[.707,0,0,.707],fov_v_deg:fov,width:720,height:480,center_offset:[0,0]});
  const viewer={
    map_camera:()=>JSON.stringify(physical(36.87)),
    frame:json=>draws.push(JSON.parse(json)),
    needed:()=>[],
    configure_walk:(entity,model,graph,opt)=>{
      assert.deepEqual(JSON.parse(entity),[{id:'example',kind:'campus'}]);
      assert.deepEqual(JSON.parse(model),{campus:'example',buildings:[],floors:{}});
      assert.equal(JSON.parse(graph).format,'wayfind-graph/2');
      assert.equal(JSON.parse(opt).start.position[0],initial[0]);
      world=true;return '{"floors":1,"usablePassages":2,"heldPassages":0}';
    },
    clear_walk:()=>{ world=false; },
    spawn_walk:json=>{
      const {view, target, limits}=JSON.parse(json);
      assert.equal(limits.maxPitch,85);
      if(target.position[0]!==initial[0])return undefined;
      accepted.push(['spawnAt',target]);
      return JSON.stringify({...view.pose,center:target.position,zoom:28});
    },
    walk_weight:json=>{assert.equal(JSON.parse(json).renderWidth,720);return 1;},
    walk_to:json=>{accepted.push(['walkTo',JSON.parse(json)]);return true;},
    follow_route:(json,style)=>accepted.push(['follow',JSON.parse(json),JSON.parse(style)]),
    stop_walking:()=>accepted.push(['stop']),
    set_route_view:()=>{},
    step_walk:json=>{
      const r=JSON.parse(json);
      assert.ok(world);
      assert.equal(r.view.renderWidth,720);
      assert.equal(r.view.renderHeight,480);
      assert.equal(r.input.walk.moveAxis[1],.5);
      r.view.pose.zoom+=r.input.map[0].zoomDelta;
      return JSON.stringify({camera:physical(75),pose:r.view.pose,firstPersonWeight:1,eyeOverSupportM:1.6,
        footM:[3,4,0],support:{kind:'outdoors'},nextTurn:null,vignette:0,progress:{phase:'walking'}});
    },
  };
  const runtime=createRuntime({canvas:{},viewer,
    manifest:{origin_easting_northing:origin,origin_lonlat:initial,buildings:[],rooms:[],chunks:[]},
    reader:{},transport:{},variant:'dual',backend:'WebGL2',adapter:'test',
    camera:{ center:initial,zoom:27 },
    bindInput:handlers=>{
      bridge=handlers;
      return {api:{},dispose(){},reset(){},tick(){
        if (!bridge.walkActive())return;
        assert.equal(bridge.walkWeight(),1);
        const input={map:[{type:'transform',zoomDelta:-.25}],
          walk:{moveAxis:[0,.5],lookDegrees:[0,0],boost:false,floorStep:0},active:true};
        assert.equal(bridge.walkInput(input),true);
        delivered++;
      }};
    },
    env:{now:()=>now,size:()=>({cssW:600,cssH:400,pxW:720,pxH:480}),
      hidden:()=>false,raf:fn=>{scheduled=fn;return 1;},cancel(){},abort(){},report:e=>{throw e;}}});
  const {api}=runtime;
  runtime.initial();runtime.start(0);
  assert.equal(draws[0].fov_v_deg,36.87);
  assert.throws(()=>api.walkTo(initial),/No authored walking world/);
  assert.deepEqual(api.setWalkWorld({entities:[{id:'example',kind:'campus'}],model:'{"campus":"example","buildings":[],"floors":{}}',network:{format:'wayfind-graph/2'},start:{position:initial}}),
    {floors:1,usablePassages:2,heldPassages:0});
  assert.equal(api.getWalkState(),null);
  assert.throws(()=>api.setWalkWorld({entities:[],indoor:{},network:{}}),/model.json, not indoor/);
  assert.throws(()=>api.setWalkWorld({entities:[],network:{}}),/expected model.json JSON/);
  const off=api.onWalk(value=>state.push(value));
  api.walkTo(initial);
  api.follow([initial,[initial[0]+.0001,initial[1]]]);
  scheduled(now+=16);
  assert.equal(delivered,1);
  assert.equal(api.getZoom(),26.75);
  assert.equal(draws.at(-1).fov_v_deg,75);
  assert.equal(state[0].eyeOverSupportM,1.6);
  assert.equal(api.getWalkState().firstPersonWeight,1);
  off();api.stopWalking();api.setWalkWorld(null);
  scheduled(now+=16);
  assert.equal(draws.at(-1).fov_v_deg,36.87);
  assert.equal(api.getWalkState(),null);
  assert.throws(()=>api.setWalkWorld({entities:[],indoor:{},network:{}}),/model.json, not indoor/);
  assert.throws(()=>api.setWalkWorld({entities:[],network:{}}),/expected model.json JSON/);
  assert.deepEqual(accepted.map(a=>a[0]),['walkTo','follow','stop']);
  api.setWalkWorld({entities:[{id:'example',kind:'campus'}],model:{campus:'example',buildings:[],floors:{}},
    network:{format:'wayfind-graph/2'},start:{position:initial},settings:{airNavigation:true}});
  const before = api.getCamera();
  assert.equal(api.spawnAt([initial[0]+.01,initial[1]]),false);
  assert.deepEqual(api.getCamera(),before);
  assert.equal(api.spawnAt(initial),true);
  assert.deepEqual(api.getCenter(),initial);
  assert.equal(api.getZoom(),28);
  assert.equal(bridge.airNavigation(),true);
  api.dispose();
});
