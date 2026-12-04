import assert from 'node:assert/strict';
import test from 'node:test';
import {createCameraController} from '../web/camera-controller.mjs';

const base = {center:[118.932,32.11],zoom:16,bearing:-24,pitch:42};
function fixture({reduced=false, unlimited=false} = {}) {
  const calls=[];
  let now=10;
  const viewer={
    map_camera:(pose,...size)=>JSON.stringify({pose:JSON.parse(pose),size}),
    map_motion: json=>{
      const r=JSON.parse(json);
      calls.push(['motion',r]);
      return {duration_ms:()=>r.duration ?? 500,free:()=>calls.push(['free']),
        at:t=>JSON.stringify({...r.from,bearing:r.from.bearing+(r.to.bearing-r.from.bearing)*t/(r.duration ?? 500)})};
    },
    map_bounds: json=>{
      const r=JSON.parse(json); calls.push(['bounds',r]);
      return JSON.stringify(r.current);
    },
    map_anchor: json=>{
      const r=JSON.parse(json); calls.push(['anchor',r]);
      return JSON.stringify(r.to);
    },
    map_height: (lng,lat)=>lng > 120 ? undefined : -13,
    map_clearance: json=>{
      const r=JSON.parse(json);calls.push(['clearance',r]);
      if(r.pose.center[0]>120)throw Error('no packed ground');
      return JSON.stringify({...r.pose,zoom:r.clearance_m===500?17:24});
    },
    map_unproject: (model,w,h,x,y,z)=>JSON.stringify([base.center[0],base.center[1],z ?? -13]),
  };
  const size={cssW:800,cssH:600,pxW:1200,pxH:900};
  const make=createCameraController({initial:base,cameraLimits:unlimited?undefined:{minZoom:13.5,maxZoom:21,maxPitch:72},viewer,
    verify:()=>{},changed:()=>calls.push(['changed']),size:()=>size,
    prepared:()=>({model:'camera',size}),presented:()=>[...base.center,-13],
    refresh:()=>calls.push(['resize']),now:()=>now,reducedMotion:()=>reduced,report:e=>assert.fail(e)});
  let input;
  make.bind(data=>{
    input=data;
    return {tick:()=>{},reset:()=>{},dispose:()=>calls.push(['input disposed'])};
  });
  return {...make,input,calls,advance:dt=>{now+=dt;make.tick(now);}};
}

test('partial jump, persistent padding, terrain, bounds and camera constraints',()=>{
  const {api,calls}=fixture();
  const events=[];
  const off=api.on('move',e=>events.push(e.type));
  api.on('moveend',e=>events.push(e.type));
  api.jumpTo({bearing:360,padding:{left:90,top:20}});
  api.jumpTo({padding:{right:40}});
  assert.deepEqual(api.getCamera(),{...base,bearing:0,padding:{top:20,right:40,bottom:0,left:90}});
  assert.deepEqual(events,['move','moveend','move','moveend']);
  api.jumpTo({padding:0});
  assert.equal(api.getCamera().padding,undefined);
  api.setMinPitch(5); api.steer(15,-100);
  assert.equal(api.getBearing(),15); assert.equal(api.getPitch(),5);
  api.setMaxPitch(68); api.steer(0,100);
  assert.equal(api.getPitch(),68); assert.equal(api.getMaxPitch(),68);
  api.setMinZoom(17); assert.equal(api.getZoom(),17);
  api.setMaxZoom(20); api.jumpTo({zoom:22}); assert.equal(api.getZoom(),20);
  assert.throws(()=>api.setMinZoom(22),RangeError);
  assert.throws(()=>api.jumpTo({padding:-4}),RangeError);
  assert.throws(()=>api.setCamera({...base,pitch:90}),RangeError);
  assert.throws(()=>api.jumpTo({center:[0,86]}),RangeError);
  assert.equal(api.groundHeight(base.center),-13); assert.equal(api.groundHeight([121,40]),null);
  assert.equal(api.unproject(120,340)[2],-13); assert.equal(api.unproject(120,340,7)[2],7);
  const area=[[118.9,32],[118.94,32.12]];
  api.cameraForBounds(area,{padding:30,bearing:45,pitch:51,maxZoom:19});
  assert.deepEqual(calls.at(-1)[1].options,{padding:{top:30,right:30,bottom:30,left:30},bearing:45,pitch:51,maxZoom:19});
  off(); api.resize(); api.jumpTo({pitch:51});
  assert.equal(events.at(-1),'moveend'); assert.deepEqual(calls.at(-2),['resize']);
});

test('frame-driven animations, dispatch, interruption and listener cleanup',()=>{
  const {api,calls,input,advance,dispose}=fixture();
  const seen=[];
  const finish=e=>seen.push([e.type,e.camera.bearing]);
  api.on('move',finish);api.on('moveend',finish);
  api.flyTo({bearing:16,curve:1.3,duration:300,essential:true});
  assert.equal(calls[0][1].curve,1.3);
  advance(150); assert.equal(api.getBearing(),-4);
  advance(150); assert.equal(api.getBearing(),16);
  assert.deepEqual(seen,[['move',-4],['move',16],['moveend',16]]);
  api.easeTo({bearing:40,duration:120});advance(60);
  assert.equal(api.getBearing(),28);
  input.interrupt();advance(100);
  assert.equal(api.getBearing(),28);assert.deepEqual(seen.at(-1),['moveend',28]);
  input.apply({},[100,200],[125,210]);
  assert.equal(calls.at(-1)[0],'anchor');
  const pointer={pointerId:2};
  const picked=[];
  const off=api.on('click',e=>picked.push(e));
  input.click(80,70,pointer);off();input.click(40,40,pointer);
  assert.deepEqual(picked,[{type:'click',point:{x:80,y:70},lngLat:[...base.center,-13],originalEvent:pointer}]);
  api.off('moveend',finish);
  dispose();assert.equal(calls.at(-1)[0],'input disposed');
});

test('reduced motion still honors essential camera animations',()=>{
  const {api,calls}=fixture({reduced:true});
  api.flyTo({zoom:18,duration:700});assert.equal(api.getZoom(),18);assert.equal(calls.length,1);
  api.easeTo({bearing:35,duration:700,essential:true});assert.equal(calls.at(-1)[0],'motion');
});

test('height is resolved before moving; explicit flights carry one destination and permit steep pitch',()=>{
  const {api,calls,advance}=fixture({unlimited:true});
  assert.equal(api.getMaxPitch(),85);
  assert.equal(api.cameraAtHeight(500,{pitch:80}).pitch,80);
  assert.deepEqual(api.getCamera(),base);
  assert.equal(calls.at(-1)[1].clearance_m,500);
  assert.equal(calls.at(-1)[1].height,600);
  assert.throws(()=>api.flyTo({zoom:18,heightAboveGroundM:500}),/not both/);
  assert.throws(()=>api.jumpTo({heightAboveGroundM:-1}),RangeError);
  assert.throws(()=>api.flyTo({center:[121,30],heightAboveGroundM:500}),/no packed ground/);
  assert.deepEqual(api.getCamera(),base);
  api.flyTo({center:[118.93,32.115],heightAboveGroundM:500,pitch:0,duration:160});
  assert.equal(calls.at(-1)[1].to.zoom,17);
  assert.equal(calls.at(-1)[1].to.pitch,0);
  advance(160);
  assert.deepEqual(api.getCamera(),{...base,center:[118.93,32.115],zoom:17,pitch:0});
});
