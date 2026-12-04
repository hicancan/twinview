import assert from 'node:assert/strict';
import test from 'node:test';
import {createRuntime} from '../web/runtime.mjs';
import {sceneCamera} from './camera-model-mock.mjs';

function mount(adaptiveResolution) {
  let callback, hidden=false, now=0, raster=[600,300,7_200_000,16.667];
  const canvas={width:0,height:0};
  const observation=[], drawn=[];
  const manifest={
    palette:{},chunks:[],buildings:[],rooms:[],
    origin_easting_northing:[682095.93,3554259.07],origin_lonlat:[118.93,32.11],
  };
  const viewer={
    map_camera:(pose,w,h,pw,ph)=>JSON.stringify(sceneCamera(JSON.parse(pose),manifest.origin_easting_northing,w,h,pw,ph)),
    frame(json){drawn.push(JSON.parse(json));now+=4;},
    needed:()=>[],
    observe_frame(stamp){observation.push(stamp);raster=[450,225,5_600_000,16.667];},
    reset_frame_timing(){observation.push('reset');},
    raster_metrics:()=>raster,
  };
  const runtime=createRuntime({
    canvas,manifest,viewer,adaptiveResolution,
    reader:{},transport:{bytes:1024,requests:2},adapter:'test',backend:'WebGPU',variant:'dual',
    env:{epoch:0,now:()=>now,size:()=>({cssW:400,cssH:200,pxW:600,pxH:300}),
      raf:fn=>{callback=fn;return 1;},cancel:()=>{},abort:()=>{},hidden:()=>hidden,report:e=>assert.fail(e)},
  });
  runtime.initial();
  runtime.start(5);
  const stats=[];
  const unsubscribe=runtime.api.onFrame(value=>stats.push(value));
  return {drawn,observation,stats,canvas,frame:(stamp,hide=false)=>{hidden=hide;now=stamp;callback(stamp);},
    dispose(){unsubscribe();runtime.dispose();}};
}

test('adaptive raster feedback never changes the presentation viewport or camera',()=>{
  const r=mount(true);
  assert.deepEqual(r.stats[0].renderSize,[600,300]);
  assert.deepEqual(r.observation,[]);
  r.frame(20);
  r.frame(45);
  const stats=r.stats.at(-1);
  assert.deepEqual(stats.renderSize,[450,225]);
  assert.deepEqual(stats.presentationSize,[600,300]);
  assert.deepEqual(stats.viewportCss,[400,200]);
  assert.equal(stats.frameIntervalMs,25);
  assert.equal(stats.frameBuildMs,4);
  assert.equal(stats.frameBudgetMs,16.667);
  assert.equal(stats.renderTargetBytes,5_600_000);
  assert.equal(stats.sceneBytes,1024);
  assert.deepEqual(r.canvas,{width:600,height:300});
  assert.deepEqual(r.drawn[0],r.drawn[2]);
  r.frame(70,true);
  assert.deepEqual(r.observation,[20,45,'reset']);
  assert.equal(r.stats.at(-1).frameIntervalMs,null);
  r.dispose();
});

test('fixed-raster measurement baseline does not observe or reset feedback',()=>{
  const r=mount(false);
  r.frame(20);
  r.frame(45,true);
  assert.deepEqual(r.stats.at(-1).renderSize,[600,300]);
  assert.deepEqual(r.observation,[]);
  r.dispose();
});
