import assert from 'node:assert/strict';
import test from 'node:test';
import {createRuntime} from '../web/runtime.mjs';
import {sceneCamera} from './camera-model-mock.mjs';

test('active routes follow F1 zoom and pixel ratio while floor state stays independent',()=>{
  const origin=[682095.93,3554259.068], center=[118.93,32.11], calls=[];
  let draw, css=500, physical=1000, stats;
  const manifest={origin_easting_northing:origin,origin_lonlat:center,buildings:['test/house'],
    rooms:[],chunks:[],palette:{}};
  const runtime=createRuntime({
    manifest,canvas:{},reader:{read:()=>assert.fail('overlays must not fetch scene data')},
    transport:{mode:'range',requests:1,bytes:0}, backend:'WebGPU',
    viewer:{
      map_camera:(json,w,h,pw,ph)=>JSON.stringify(sceneCamera(JSON.parse(json),origin,w,h,pw,ph)),
      needed:()=>[],frame:()=>calls.push(['frame']),
      set_route_view:(zoom,ratio)=>calls.push(['routeView',zoom,ratio]),
      set_routes:input=>calls.push(['routes',JSON.parse(input)]),
      set_floor:input=>calls.push(['floor',JSON.parse(input)]),
    },
    env:{now:()=>0,hidden:()=>false,size:()=>({cssW:css,cssH:css,pxW:physical,pxH:physical}),
      raf:fn=>(draw=fn,1),cancel:()=>{},abort:()=>{},report:e=>assert.fail(e)},
  });
  runtime.initial();runtime.start(0);
  const r=runtime.api;
  r.onFrame(next=>{stats=next;});
  const routes=[[center,{position:[118.9301,32.11],level:2,heightM:-10,building:'test/house'}]];
  r.setRoutes(routes,0);
  r.setCamera({center,zoom:18,bearing:0,pitch:25});
  draw(16);
  assert.equal(stats.error,null);
  assert.deepEqual(calls.slice(-3),[['routes',{routes,chosen:0}],['routeView',18,2],['frame']]);
  draw(32);
  assert.deepEqual(calls.slice(-2),[['frame'],['frame']]);
  css=800;physical=1200;
  r.setCamera({center,zoom:17.25,bearing:15,pitch:5});
  r.setFloor(null);
  draw(48);
  assert.deepEqual(calls.slice(-3),[['floor',null],['routeView',17.25,1.5],['frame']]);
  r.setRoutes([],0);r.setCamera({center,zoom:16,bearing:0,pitch:0});draw(64);
  assert.deepEqual(calls.slice(-2),[['routes',{routes:[],chosen:0}],['frame']]);
  r.dispose();
});
