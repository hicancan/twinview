import assert from 'node:assert/strict';
import test from 'node:test';
import {bindCameraInput,gamepadSample,mouseWheelSample} from '../web/camera-input.mjs';

test('browser encodes physical pads and preserves explicit scroll policy',()=>{
  const base={deltaX:0,deltaY:21.5,deltaMode:0,ctrlKey:false};
  assert.deepEqual(mouseWheelSample(base,500),{kind:'trackpadPan',delta:[0,21.5]});
  assert.deepEqual(mouseWheelSample(base,500,'wheel'),{kind:'wheel',delta:[0,21.5]});
  assert.equal(mouseWheelSample({...base,ctrlKey:true},500,'wheel').kind,'trackpadPinch');
  assert.deepEqual(mouseWheelSample({deltaX:0,deltaY:-3,deltaMode:1},500),{kind:'wheel',delta:[0,-48]});
  assert.deepEqual(mouseWheelSample({deltaX:0,deltaY:-1,deltaMode:2},500),{kind:'wheel',delta:[0,-500]});
  assert.deepEqual(gamepadSample({mapping:'standard',axes:[.5,-.7,.3,-.2],
    buttons:Array.from({length:12},(_,i)=>({pressed:i===10}))}),
    {type:'controller',moveAxis:[.5,.7],lookAxis:[.3,.2],boost:true});
  assert.deepEqual(gamepadSample({mapping:'',axes:[1,1,1,1],buttons:[]}),
    {type:'controller',moveAxis:[0,0],lookAxis:[0,0],boost:false});
});

test('external input and normalized height require no DOM changes',()=>{
  const owner=new EventTarget(), doc=new EventTarget();
  owner.navigator={};owner.screen={};doc.defaultView=owner;
  const canvas={ownerDocument:doc,style:{touchAction:'pan-y'},getAttribute:()=>null,
    getBoundingClientRect:()=>({width:800,height:600,left:0,top:0})};
  const calls=[],frames=[];
  const core={
    settings:()=>JSON.stringify({inertiaMs:180,singleFingerZoomReversed:false}),
    configure:data=>calls.push(['settings',JSON.parse(data)]),
    push:(event,at)=>{calls.push(['push',JSON.parse(event),at]);return true;},
    frame:(w,h,b,weight,t)=>{
      frames.push({w,h,b,weight,t});
      return JSON.stringify({map:[{type:'transform',before:[100,120],after:[118,123],
        zoomDelta:.1,bearingDelta:3,pitchDelta:1}],active:false,interrupted:true,
        walk:{moveAxis:[0,weight],lookDegrees:[0,0],boost:false,floorStep:0,groundTap:null},joystick:null});
    },
    height_blend:()=>.5,
    reset:()=>calls.push(['reset']),free:()=>calls.push(['free']),
  };
  const input=bindCameraInput(canvas,core,{read:()=>({zoom:17,bearing:12,pitch:45}),
    apply:(value,a,b)=>calls.push(['change',value,a,b]),
    interrupt:()=>calls.push(['interrupt']),end:()=>calls.push(['end'])},{interactive:false,now:()=>10});
  let walk;
  input.api.configure({inertiaMs:160});assert.equal(input.api.getSettings().inertiaMs,160);
  assert.throws(()=>input.api.configure({inertiaMs:Infinity}),TypeError);
  const off=input.api.onInput(e=>{walk=e.walk;});
  input.api.setHeightSource(()=>input.api.weightFromHeight(6,1.6,20));
  input.api.push({type:'virtual',moveAxis:[0,1],lookDegrees:[0,0]});
  input.tick(15);
  assert.deepEqual(frames,[{w:800,h:600,b:12,weight:.5,t:15}]);
  assert.deepEqual(walk.moveAxis,[0,.5]);
  assert.deepEqual(calls.slice(2),[
    ['interrupt'],['change',{zoom:17.1,bearing:15,pitch:46},[100,120],[118,123]],['end'],
  ]);
  off(); input.dispose();
  assert.deepEqual(calls.slice(-2),[['reset'],['free']]);
  assert.equal(canvas.style.touchAction,'pan-y');
});
