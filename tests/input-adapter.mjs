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

function liveInput(){
  let t=0,walking=false;
  const owner=new EventTarget(),doc=new EventTarget(),canvas=new EventTarget();
  owner.navigator={};owner.screen={};doc.defaultView=owner;
  Object.assign(canvas,{ownerDocument:doc,style:{},getAttribute:()=>'0',getBoundingClientRect:()=>({width:8,height:8}),
    focus(){},setPointerCapture(){},hasPointerCapture:()=>false});
  const core={settings:()=>'{}',push:()=>true,reset(){},free(){}};
  const input=bindCameraInput(canvas,core,{walkActive:()=>walking},{now:()=>t});
  const event=(target,type,props={})=>{
    const e=new Event(type,{cancelable:true});
    Object.defineProperties(e,Object.fromEntries(Object.entries(props).map(([k,v])=>[k,{value:v}])));
    target.dispatchEvent(e);
  };
  const key=(code,pressed)=>input.api.push({type:'key',key:code,pressed});
  return {input,key,owner,doc,canvas,event,time:v=>{t=v;},walk:v=>{walking=v;}};
}
test('only a live navigation input holds uploads; held walk keys release on blur and never latch on repeat',()=>{
  const r=liveInput(), held=()=>r.input.engaged();r.key('ShiftLeft',true);r.key('KeyW',true);
  r.input.api.push({type:'controller',moveAxis:[0,0],lookAxis:[0,0],boost:false});
  assert.equal(held(),false);r.key('ArrowLeft',true);r.key('ArrowLeft',true);r.key('ArrowLeft',false);
  assert.equal(held(),false);r.walk(true);r.key('KeyW',true);assert.ok(held());
  r.event(r.owner,'blur');assert.equal(held(),false);r.key('KeyW',true);
  r.doc.hidden=true;r.event(r.doc,'visibilitychange');assert.equal(held(),false);
  r.key('KeyW',true);r.input.api.push({type:'cancel'});assert.equal(held(),false);
  r.input.dispose();
});
test('walk gestures hold until the last contact, wheel expires, and untrusted DOM input cannot hold the queue',()=>{
  const r=liveInput(), held=()=>r.input.engaged(),push=data=>r.input.api.push(data);
  r.walk(true);
  for(const id of [7,9])push({type:'pointer',phase:'down',id});
  push({type:'pointer',phase:'cancel',id:7});assert.ok(held());
  push({type:'pointer',phase:'up',id:9});assert.equal(held(),false);
  push({type:'relativeLook',delta:[0,0]});assert.equal(held(),false);
  push({type:'scroll',delta:[0,1]});assert.ok(held());r.time(101);assert.equal(held(),false);
  r.event(r.canvas,'pointerdown',{button:0,pointerId:4,pointerType:'mouse',clientX:0,clientY:0,isTrusted:false});
  assert.equal(held(),false);r.event(r.canvas,'lostpointercapture',{pointerId:4,clientX:0,clientY:0});
  // A trusted zoom key can change its printed symbol between down and up.
  const kd=(type,props)=>r.event(r.canvas,type,{isTrusted:true,...props});
  kd('keydown',{code:'Minus',key:'-'});assert.ok(held());
  kd('keyup',{code:'Minus',key:'_'});assert.equal(held(),false);
  kd('keydown',{code:'ArrowLeft',key:'ArrowLeft',ctrlKey:true});assert.equal(held(),false);
  r.input.dispose();
});
