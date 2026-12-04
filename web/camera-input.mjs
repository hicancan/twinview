// DOM adapter only. The same Rust recognizer decides what every sample means.
const codeMap = new Set(['KeyW','KeyA','KeyS','KeyD','ArrowUp','ArrowLeft','ArrowDown','ArrowRight',
  'KeyQ','KeyE','PageUp','PageDown','ShiftLeft','ShiftRight']);
const axes = v => Number.isFinite(v) ? Math.max(-1,Math.min(1,v)) : 0;

export function mouseWheelSample(event,height,interpretation='auto') {
  const scale=event.deltaMode===1 ? 16 : event.deltaMode===2 ? height : 1;
  const delta=[event.deltaX*scale,event.deltaY*scale];
  // The standardized control modifier identifies synthetic pinch. Browsers
  // don't identify the physical device for unmodified wheel events.
  const touchlike=event.deltaMode===0 &&
    (event.deltaX!==0 || Math.abs(event.deltaY)%1!==0 || Math.abs(event.deltaY)<36);
  const kind=event.ctrlKey ? 'trackpadPinch' :
    (interpretation==='trackpad' || (interpretation==='auto'&&touchlike) ? 'trackpadPan' : 'wheel');
  return {kind,delta};
}
export function gamepadSample(pad) {
  if (!pad || pad.mapping!=='standard' || pad.axes.length<4) {
    return {type:'controller',moveAxis:[0,0],lookAxis:[0,0],boost:false};
  }
  const [x,y,r,s]=pad.axes;
  return {type:'controller',moveAxis:[axes(x),-axes(y)],lookAxis:[axes(r),-axes(s)],boost:!!pad.buttons[10]?.pressed};
}

export function bindCameraInput(canvas, recognizer, {read,apply,interrupt,end,click,walkInput,walkWeight,walkActive,airNavigation},
  {interactive=true, now=()=>performance.now(), report=error=>console.error(error)}={}) {
  const doc=canvas.ownerDocument, owner=doc.defaultView ?? window;
  const events=new AbortController(), opts={signal:events.signal}, captured=new Set(), originals=new Map();
  // These sets represent live physical or explicitly injected controls. Camera
  // easing, autonomous walking and idle controller samples are not held input.
  const contacts=new Set(), keys=new Set(), keyNames=new Map();
  let pulseUntil=-Infinity;
  const callbacks=new Set(), oldAction=canvas.style.touchAction, oldTab=canvas.getAttribute('tabindex');
  let dirty=false, active=false, disposed=false, serial=0, generation=0, gamepadIndex=null, wheelPolicy='auto';
  let settings=JSON.parse(recognizer.settings()), heightSource=null, gyro=false, screenAngle=null;
  const rect=()=>canvas.getBoundingClientRect();
  const local=e=>{const r=rect();return [e.clientX-r.left,e.clientY-r.top];};
  const on=(src,name,fn,extra)=>src.addEventListener(name,fn,{...opts,...extra});
  function push(data, at=now(), live=true) {
    if (disposed) return false;
    const ok=recognizer.push(JSON.stringify(data),at);
    if (ok && live) {
      if (data.type==='cancel') {
        contacts.clear();keys.clear();keyNames.clear();pulseUntil=-Infinity;
      } else if (data.type==='pointer') {
        if (data.phase==='down') contacts.add(data.id);
        if (data.phase==='up'||data.phase==='cancel') contacts.delete(data.id);
      } else if (data.type==='key') {
        if (!data.pressed) keys.delete(data.key);
        else if (data.key.startsWith('Arrow') || data.key==='ZoomIn' || data.key==='ZoomOut' ||
            (!data.key.startsWith('Shift') && (walkActive?.() || (walkWeight?.() ?? heightSource?.() ?? 0)>0)))
          keys.add(data.key);
      } else if ((data.type==='scroll'||data.type==='relativeLook') && data.delta.some(v=>v!==0)) {
        // Wheel and pointer lock have no matching "up". Match the recognizer's
        // wheel quiet period, measured at delivery, not at a replay timestamp.
        pulseUntil=now()+100;
      }
    }
    dirty ||= ok;
    return ok;
  }
  function release(id) {
    try {if (canvas.hasPointerCapture(id))canvas.releasePointerCapture(id);} catch (_) { /* Detached canvas. */ }
  }
  function reset() {
    const ids=[...captured];captured.clear();ids.forEach(release);
    originals.clear(); contacts.clear(); keys.clear(); keyNames.clear(); pulseUntil=-Infinity;
    generation++;
    recognizer.reset();
    active=false;dirty=true;
  }
  function clock(e) {
    const value=e.timeStamp,t=now();
    return value>=0 && Math.abs(t-value)<60000 ? value : t;
  }
  function pointer(e,phase) {
    if (phase==='down') {
      if (doc.pointerLockElement===canvas || (e.button!==0&&e.button!==2)) return;
      if (captured.size>=2 || (captured.size && e.pointerType!=='touch')) return;
      e.preventDefault();
      captured.add(e.pointerId);
      try {canvas.setPointerCapture(e.pointerId);} catch (_) { /* Synthetic or detached. */ }
      if (e.button===0 && e.pointerType!=='touch')canvas.focus({preventScroll:true});
    } else if (!captured.has(e.pointerId)) return;
    if (phase==='up') serial=(serial+1)>>>0 || 1;
    const token=phase==='up' ? serial : 0;
    if (token) {
      originals.set(token,e);
      if (originals.size>32)originals.delete(originals.keys().next().value);
    }
    push({type:'pointer',id:e.pointerId>>>0,device:e.pointerType==='touch'?'touch':e.pointerType==='pen'?'pen':'mouse',
      phase,point:local(e),modifiers:{rotate:e.button===2||e.ctrlKey,shift:e.shiftKey},token},clock(e),e.isTrusted!==false || phase==='up' || phase==='cancel');
    if (phase==='up'||phase==='cancel') {
      captured.delete(e.pointerId);
      release(e.pointerId);
    }
  }
  function key(e,pressed) {
    if (pressed && (e.metaKey || e.altKey || e.ctrlKey)) return;
    const zoom=e.key==='+'||e.key==='=' ? 'ZoomIn' : e.key==='-' ? 'ZoomOut' : null;
    // The symbol can change before keyup (e.g. Minus then Shift). Release
    // the original logical key and don't cancel a second physical zoom key.
    const code=(!pressed && keyNames.get(e.code)) || (codeMap.has(e.code) ? e.code : zoom);
    if (!code) return;
    if(pressed)keyNames.set(e.code,code);
    else {
      keyNames.delete(e.code);
      if([...keyNames.values()].includes(code))return;
    }
    // Don't consume text keys at map height, or prevent floor/browser actions
    // elsewhere on the page. Hold Shift without trapping its key events.
    if (pressed && (code.startsWith('Arrow')||zoom||(airNavigation?.() && /^Key[WASD]$/.test(code))||((walkWeight?.() ?? heightSource?.() ?? 0)>0 && !code.startsWith('Shift')))) {
      e.preventDefault();
    }
    push({type:'key',key:code,pressed},clock(e),e.isTrusted!==false || !pressed);
  }
  function connectedPad() {
    try {return [...(owner.navigator.getGamepads?.() ?? [])].find(p=>p?.connected&&p.mapping==='standard')?.index ?? null;}
    catch (_) {return null;}
  }
  if (interactive) {
    canvas.style.touchAction='none';
    if (oldTab===null)canvas.tabIndex=0;
    for (const [event,phase] of [['pointerdown','down'],['pointermove','move'],['pointerup','up'],
      ['pointercancel','cancel'],['lostpointercapture','cancel']]) on(canvas,event,e=>pointer(e,phase));
    on(canvas,'wheel',e=>{
      if ((!e.deltaX&&!e.deltaY)||captured.size) return;
      e.preventDefault();
      const {kind,delta}=mouseWheelSample(e,rect().height,wheelPolicy);
      push({type:'scroll',kind,point:local(e),delta},clock(e),e.isTrusted!==false);
    },{passive:false});
    on(canvas,'contextmenu',e=>e.preventDefault());
    on(canvas,'keydown',e=>key(e,true));
    on(canvas,'keyup',e=>key(e,false));
    on(canvas,'blur',()=>{if (doc.pointerLockElement!==canvas)reset();});
    on(doc,'mousemove',e=>{
      if (doc.pointerLockElement===canvas) push({type:'relativeLook',delta:[e.movementX,e.movementY]},clock(e),e.isTrusted!==false);
    });
    on(doc,'pointerlockchange',()=>{if(doc.pointerLockElement!==canvas)reset();});
    on(owner,'gamepadconnected',()=>{gamepadIndex=connectedPad();});
    on(owner,'gamepaddisconnected',()=>{gamepadIndex=connectedPad();push(gamepadSample(null));});
    gamepadIndex=connectedPad();
  }
  on(owner,'blur',reset);
  on(doc,'visibilitychange',()=>{if(doc.hidden)reset();});
  function orientation(e) {
    if (!gyro || ![e.alpha,e.beta,e.gamma].every(Number.isFinite))return;
    const angle=owner.screen.orientation?.angle ?? Number(owner.orientation ?? 0);
    if (screenAngle!==angle){screenAngle=angle;push({type:'orientation',sample:null});}
    const a=angle*Math.PI/180;
    push({type:'orientation',sample:[-e.alpha,e.beta*Math.cos(a)+e.gamma*Math.sin(a)]},clock(e));
  }
  on(owner,'deviceorientation',orientation);
  const api={
    getSettings() { return {...settings}; },
    configure(patch) {
      if (disposed)throw Error('Input is disposed');
      if (!patch||typeof patch!=='object'||Array.isArray(patch))throw new TypeError('expected input tuning');
      const next={...settings};
      for (const [key,value] of Object.entries(patch)) {
        if (!Object.hasOwn(next,key)||typeof next[key]!==typeof value||
            (typeof value==='number'&&!Number.isFinite(value))) throw new TypeError('invalid input setting '+key);
        next[key]=value;
      }
      recognizer.configure(JSON.stringify(next));settings=next;dirty=true;
    },
    setWheelInterpretation(policy) {
      if (disposed)throw Error('Input is disposed');
      if(!['auto','wheel','trackpad'].includes(policy))throw new TypeError('invalid wheel interpretation');
      wheelPolicy=policy;
    },
    push,
    onInput(callback) {
      if (disposed)throw Error('Input is disposed');
      if(typeof callback!=='function')throw new TypeError('expected input callback');
      callbacks.add(callback);return ()=>callbacks.delete(callback);
    },
    setHeightSource(source) {
      if (disposed)throw Error('Input is disposed');
      if(source!==null&&typeof source!=='function')throw new TypeError('expected a function of the current camera height');
      heightSource=source;dirty=true;
    },
    weightFromHeight(eye,walkAt,mapAt) {
      if (disposed)throw Error('Input is disposed');
      return recognizer.height_blend(eye,walkAt,mapAt);
    },
    async requestPointerLock() {
      if(disposed||!interactive||!canvas.requestPointerLock)return false;
      if(doc.pointerLockElement===canvas)return true;
      canvas.focus({preventScroll:true});
      return new Promise(resolve=>{
        const done=()=>{clearTimeout(timer);doc.removeEventListener('pointerlockchange',done);
          doc.removeEventListener('pointerlockerror',done);resolve(doc.pointerLockElement===canvas);};
        const timer=setTimeout(done,900);
        doc.addEventListener('pointerlockchange',done,{once:true});
        doc.addEventListener('pointerlockerror',done,{once:true});
        try {canvas.requestPointerLock()?.catch(done);} catch (_) {done();}
      });
    },
    releasePointerLock() {if(doc.pointerLockElement===canvas)doc.exitPointerLock();},
    async enableGyroscope(enabled) {
      if(typeof enabled!=='boolean')throw new TypeError('enabled must be boolean');
      if(disposed)return false;
      if(!enabled){gyro=false;screenAngle=null;push({type:'orientation',sample:null});return false;}
      const Sensor=owner.DeviceOrientationEvent;
      if(!Sensor)return false;
      try {
        if(Sensor.requestPermission && await Sensor.requestPermission()!=='granted')return false;
        if(disposed)return false;
        gyro=true;return true;
      } catch (_) {return false;}
    },
  };
  return {api,reset,
    engaged() { return contacts.size>0 || keys.size>0 || now()<pulseUntil; },
    tick(time) {
      if (gamepadIndex!==null) {
        let pad;
        try {pad=owner.navigator.getGamepads?.()?.[gamepadIndex];} catch (_) { /* Restricted documents. */ }
        push(gamepadSample(pad),time);
        if(!pad?.connected)gamepadIndex=connectedPad();
      }
      if(!dirty&&!active&&!callbacks.size&&!walkActive?.())return;
      dirty=false;
      const {width,height}=rect(), bearing=read().bearing;
      let weight=0;
      try {weight=walkWeight?.() ?? heightSource?.() ?? 0;} catch (e) {report(e);}
      const value=JSON.parse(recognizer.frame(Math.max(1,width),Math.max(1,height),bearing,Number.isFinite(weight)?weight:0,time));
      if(value.interrupted || (airNavigation?.() && value.travelAxis?.some(x=>x!==0)))interrupt();
      const currentGeneration=generation;
      const consumed = walkInput?.(value) ?? false;
      for(const action of value.map) {
        if(disposed||generation!==currentGeneration)break;
        if (action.type==='click') {
          click(...action.point,originals.get(action.token) ?? null);
        } else if (!consumed) {
          const v=read();
          apply({zoom:v.zoom+action.zoomDelta,bearing:v.bearing+action.bearingDelta,
            pitch:v.pitch+action.pitchDelta},action.before,action.after);
        }
      }
      if (!value.pending)originals.clear();
      if (disposed||generation!==currentGeneration)return;
      active=value.active;
      dirty ||= value.pending;
      if (!active)end();
      for(const fn of [...callbacks]) {
        if(disposed)break;
        try {fn(value);} catch (error) {report(error);}
      }
    },
    dispose() {
      if(disposed)return;
      events.abort();api.releasePointerLock();reset();callbacks.clear();recognizer.free();
      disposed=true;
      if(interactive) {
        canvas.style.touchAction=oldAction;
        if(oldTab===null)canvas.removeAttribute('tabindex');
      }
    },
  };
}
