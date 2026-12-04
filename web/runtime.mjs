import {geoScenePoint, shiftCenter} from './camera.mjs';
import {createCameraController} from './camera-controller.mjs';
import {intervals, projection} from './map.mjs';
import {labelVisibility} from './visibility.mjs';

import {detailStream} from './detail-stream.mjs';

const NONE = 0xffffffff;
const modes = new Map([['lit',1],['free',2],['busy',3]]);
function unit(value, name) {
  if (!Number.isFinite(value) || value < 0 || value > 1) {
    throw new RangeError(`${name} must be a finite number in [0, 1]`);
  }
  return value;
}
const noHit = () => ({building:null,room:null});
const emptyIntent = Object.freeze({
  map:[], walk:{moveAxis:[0,0],lookDegrees:[0,0],boost:false,floorStep:0,groundTap:null},
  joystick:null, active:false, pending:false, interrupted:false,
});
function encoded(value, label) {
  if (typeof value === 'string') return value;
  if (!value || typeof value !== 'object') throw new TypeError(`expected ${label} JSON`);
  return JSON.stringify(value);
}
export function createRuntime({canvas,viewer,manifest,reader,transport,variant,backend,adapter,
  camera: initialCamera,cameraLimits,bindInput,channel,adaptiveResolution=true,env}) {
  const origin = [...manifest.origin_easting_northing];
  const labelDepth = labelVisibility(viewer,origin);
  const buildings = Object.freeze([...manifest.buildings]), rooms = Object.freeze([...manifest.rooms]);
  const buildingIndex = new Map(buildings.map((id,i)=>[id,i]));
  const roomIndex = new Map(rooms.map((id,i)=>[id,i]));
  const listeners = new Set(), samples = [], pendingPresentedIds = new Set();
  let legacyLoadedCount = 0;
  const started = env.epoch ?? env.now();
  let time = new Date().toISOString(), sceneJSON, toScreen, size, prior = null, fps = null, lastSample = -Infinity;
  let lastStats = null, first = null, firstDetail = null, drawnJSON, error = null;
  let requestId, dead = false;
  let frameIntervalMs = null, frameBuildMs = null;
  const resetTiming = () => {
    samples.length=0; prior=null; fps=null; lastSample=-Infinity;
    frameIntervalMs=null; frameBuildMs=null;
    if (adaptiveResolution) viewer.reset_frame_timing?.();
  };
  const stopObservingVisibility = env.visibility?.(resetTiming);
  let roomModes = new Map(), nextRoomModes = null, scheduleActive = false, highlight = null, changedHighlight = false;
  let hidden = new Set(), nextHidden = null;
  let dark = false, flatten = 1, fade = 0, gradeDirty = false, buildingViewDirty = false;

  let routesActive = false, routeViewport;
  let walking = null, walkInput = null;
  const walkListeners = new Set();
  function routeView() {
    if (!routesActive) return;
    const {zoom} = camera.api.getCamera();
    const pixelRatio = size.pxH / size.cssH;
    if (routeViewport?.[0] !== zoom || routeViewport?.[1] !== pixelRatio) {
      viewer.set_route_view(zoom,pixelRatio);
      routeViewport = [zoom,pixelRatio];
    }
  }

  const verify = () => { if (dead) throw Error('Renderer is disposed'); };
  function measure() {
    const next = env.size(canvas);
    if (!size || next.cssW !== size.cssW || next.cssH !== size.cssH
        || next.pxW !== size.pxW || next.pxH !== size.pxH) {
      size = next;
      if (canvas.width !== next.pxW) canvas.width = next.pxW;
      if (canvas.height !== next.pxH) canvas.height = next.pxH;
      sceneJSON = null;
      if (walking) walking.camera = null;
    }
    return size;
  }
  const camera = createCameraController({
    initial:{center:shiftCenter(manifest.origin_lonlat,-40,-545),zoom:17.2,bearing:0,pitch:51},
    camera:initialCamera,cameraLimits,viewer,verify,changed:source=>{
      sceneJSON=null;
      if (walking && source !== 'walking') walking.camera=null;
    },
    walkActive:()=>walking !== null,
    airNavigation:()=>walking?.airNavigation ?? false,
    walkWeight:()=>walking
      ? viewer.walk_weight(JSON.stringify(camera.walkingView(measure()))) : undefined,
    walkInput:frame=>{
      if (!walking) return false;
      walkInput=frame;
      return true;
    },
    size:measure,prepared:()=>{ prepare(); return {model:sceneJSON,size}; },
    refresh:()=>{ env.measure?.(); measure(); },
    presented:(x,y)=>{
      const {cssW,cssH} = measure();
      return drawnJSON ? JSON.parse(viewer.map_unproject(drawnJSON,cssW,cssH,x,y)) : null;
    },
    now:env.now,reducedMotion:env.reducedMotion ?? (()=>false),report:env.report,
  });
  const input = camera.bind(bindInput);
  function prepare() {
    measure();
    // Internal replay harness only. Public attach never sets this environment hook.
    const replay = env.replayCamera?.();
    if (!sceneJSON || (replay != null && replay !== sceneJSON)) {
      sceneJSON = replay ?? walking?.camera ?? camera.model(size);
      toScreen = projection(JSON.parse(sceneJSON),size.cssW,size.cssH);
    }
  }
  function stepWalking(now) {
    if (!walking) return null;
    const before = walking.clock;
    walking.clock = now;
    const intent = walkInput ?? emptyIntent;
    walkInput = null;
    const {limits,...view} = camera.walkingView(measure());
    if (camera.hasWalkMotion()) {
      // Rendering a sample never feeds an intermediate position to the body.
      walking.camera=viewer.preview_walk_start(JSON.stringify(view));
      sceneJSON=null;
      return null;
    }
    const result = JSON.parse(viewer.step_walk(JSON.stringify({
      view, limits, input:intent, elapsedS: before == null ? 0 : Math.max(0,(now-before)/1000),
    })));
    walking.camera=JSON.stringify(result.camera);
    sceneJSON=null;
    const active = intent.active || ['walking','passage'].includes(result.progress.phase)
      || intent.walk.moveAxis.some(x=>x!==0) || intent.walk.lookDegrees.some(x=>x!==0)
      || (walking.airNavigation && intent.travelAxis?.some(x=>x!==0));
    camera.adoptWalk(result.pose,active);
    if (intent.walk.groundTap && active) routesActive=true;
    return result;
  }
  function publishWalk(result) {
    if (!result || !walking) return;
    const {camera:resolved,pose,...details}=result;
    walking.last=Object.freeze(details);
    for (const callback of walkListeners) {
      try { callback(walking.last); } catch (e) { env.report(e); }
    }
  }
  function notify(now) {
    if (now - lastSample > 240) { fps = intervals(samples); lastSample = now; }
    const [rasterW,rasterH,targetBytes,frameBudgetMs=null] = viewer.raster_metrics?.() ?? [size.pxW,size.pxH,null];
    const detailResidency = detail.residency?.();
    lastStats = Object.freeze({
      fps:fps?.fps ?? null,p95FrameMs:fps?.p95_frame_ms ?? null,
      sampleFrames:fps?.sample_frames ?? 0,backend,adapter,variant,
      chunksLoaded:detailResidency?.residentCount ?? legacyLoadedCount,chunksTotal:manifest.chunks.length,packMode:transport.mode,
      detailResidency:detailResidency ? Object.freeze(detailResidency) : null,
      packRequests:transport.requests,sceneBytes:transport.bytes,
      firstFrameMs:first,firstDetailMs:firstDetail,
      viewportCss:Object.freeze([size.cssW,size.cssH]),renderSize:Object.freeze([rasterW,rasterH]),
      presentationSize:Object.freeze([size.pxW,size.pxH]),renderTargetBytes:targetBytes,
      frameIntervalMs,frameBuildMs,frameBudgetMs,
      sceneTime:time,error,
    });
    for (const callback of listeners) {
      try { callback(lastStats); } catch(e) { env.report(e); }
    }
  }
  const detail = detailStream({viewer,reader,manifest,channel,now:env.now,engaged:()=>input?.engaged?.() ?? false,
    onError:e=>{error=e;},onInstall:id=>{
      if (detail.residency?.() == null) legacyLoadedCount++;
      if (firstDetail===null) pendingPresentedIds.add(id);
    }});
  function draw(now, initial = false) {
    if (dead) return;
    const drawStart = env.now();
    try {
      const visible = !env.hidden();
      if (!initial && visible && adaptiveResolution) viewer.observe_frame?.(now);
      camera.tick(now);
      if (dead) return;
      const walkingFrame=stepWalking(now);
      if (dead) return;
      prepare();
      if (nextHidden) {
        viewer.set_hidden(Uint32Array.from(nextHidden));
        hidden = nextHidden;
        nextHidden = null;
      }
      if (gradeDirty) {
        viewer.set_grade(dark);
        gradeDirty = false;
      }
      if (buildingViewDirty) {
        viewer.set_building_view(flatten,fade);
        buildingViewDirty = false;
      }
      if (nextRoomModes) {
        viewer.room_states(Uint32Array.from(nextRoomModes.keys()),Uint8Array.from(nextRoomModes.values()));
        roomModes = nextRoomModes;
        nextRoomModes = null;
      }
      if (changedHighlight) {
        viewer.highlight(buildingIndex.get(highlight) ?? NONE,roomIndex.get(highlight) ?? NONE);
        changedHighlight = false;
      }
      routeView();
      // The caller can call setCamera 120 times/s, but this is the only work site.
      viewer.frame(sceneJSON,time,env.replayTimeSeconds ?? Math.max(0,(now-started)/1000));
      drawnJSON = sceneJSON;
      publishWalk(walkingFrame);
      if (dead) return;
      labelDepth.tick();
      if (initial) return;
      if (firstDetail === null && pendingPresentedIds.size) {
        // The camera or residency can change between installation and the
        // next frame. Do not hold a stale first-detail candidate forever.
        for (const id of pendingPresentedIds) {
          if (viewer.detail_in_view(id,drawnJSON)) { firstDetail=now-started; break; }
        }
        pendingPresentedIds.clear();
      }
      if (!visible) {
        resetTiming();
      } else {
        frameBuildMs = Math.max(0,env.now()-drawStart);
        frameIntervalMs = prior !== null && now > prior ? now-prior : null;
        if (frameIntervalMs !== null) {
          samples.push(frameIntervalMs);
          if (samples.length > 120) samples.shift();
        }
        prior = now;
      }
      notify(now);
      detail.request(drawnJSON);
      // The camera, visible frame and consumer callbacks get first use of the
      // frame. Charge that work against its rAF timestamp before any upload.
      const target = lastStats.frameBudgetMs;
      detail.drain(now,target ? now+target*0.8 : Infinity);
      if (!dead) requestId = env.raf(draw);
    } catch(e) {
      if (initial) throw e;
      error = String(e);
      notify(now);
    }
  }

  function dispose() {
    if (dead) return;
    dead = true;
    if (requestId != null) env.cancel(requestId);
    detail.dispose();
    camera.dispose();
    stopObservingVisibility?.();
    env.abort();
    labelDepth.dispose();
    viewer.free?.();
    listeners.clear();
    walkListeners.clear();
  }
  const api = {
    scene: Object.freeze({buildings,rooms,origin:Object.freeze(origin)}),
    ...camera.api,
    ...(input ? {input:input.api} : {}),
    setWalkWorld(sources) {
      verify();
      if (sources === null) {
        if (walking) viewer.clear_walk();
        walking=null; walkInput=null; sceneJSON=null;
        camera.cancelWalkMotion();
        return null;
      }
      if (!sources || typeof sources !== 'object' || Array.isArray(sources)) throw new TypeError('expected published campus walking data');
      if ('indoor' in sources) throw new TypeError('setWalkWorld takes published model.json, not indoor');
      const result = JSON.parse(viewer.configure_walk(
        encoded(sources.entities,'entities.json'), encoded(sources.model,'model.json'), encoded(sources.network,'network.json (Wayfind graph/2)'),
        JSON.stringify({settings:sources.settings,doors:sources.doors,start:sources.start}),
      ));
      walking={clock:null,camera:null,last:null,airNavigation:sources.settings?.airNavigation === true};
      camera.cancelWalkMotion();
      if (sources.start) camera.api.jumpTo({center:sources.start.position});
      walkInput=null; sceneJSON=null;
      return Object.freeze(result);
    },
    spawnAt(target) {
      verify();
      if (!walking) throw Error('No authored walking world');
      if (camera.hasWalkMotion()) throw Error('Cancel the pending route start before spawning');
      const value = Array.isArray(target) ? {position:target} : target;
      const {limits,...view} = camera.walkingView(measure());
      const pose = viewer.spawn_walk(JSON.stringify({view,limits,target:value}));
      if (pose == null) return false;
      walking.clock=null;
      walking.camera=null;
      walkInput=null;
      sceneJSON=null;
      camera.api.setCamera(JSON.parse(pose));
      return true;
    },
    walkTo(target) {
      verify();
      if (!walking) throw Error('No authored walking world');
      if (camera.hasWalkMotion()) return false;
      const value = Array.isArray(target) ? {position:target} : target;
      const accepted=viewer.walk_to(encoded(value,'walking target'));
      if (accepted) routesActive=true;
      return accepted;
    },
    follow(route,style) {
      verify();
      if (!walking) throw Error('No authored walking world');
      if (!Array.isArray(route)) throw new TypeError('expected a Wayfind route path');
      if (camera.hasWalkMotion()) throw Error('Finish or cancel the route start before following');
      viewer.follow_route(JSON.stringify(route),JSON.stringify(style ?? null));
      routesActive=true;
    },
    async startFollowing(route, animation = {}, style) {
      verify();
      if (!walking) throw Error('No authored walking world');
      if (!Array.isArray(route)) throw new TypeError('expected a Wayfind route path');
      if (!animation || typeof animation !== 'object' || Array.isArray(animation) ||
          Object.hasOwn(animation,'center') || Object.hasOwn(animation,'curve')) {
        throw new TypeError('route-start camera animation must not set center or curve');
      }
      camera.cancelWalkMotion();
      verify();
      const owner = walking;
      if (!owner) throw Error('No authored walking world');
      const info = JSON.parse(viewer.plan_walk_start(JSON.stringify(route),JSON.stringify(style ?? null)));
      if (info === null) return null;
      return new Promise((resolve,reject)=>{
        const cancel = () => {
          if (!dead && walking === owner) viewer.cancel_walk_start();
          resolve(null);
        };
        try {
          camera.startWalkMotion({...animation,center:info.position},{
            cancel,
            finish(pose) {
              if (dead || walking !== owner) { resolve(null); return false; }
              try {
                const {limits,...view} = camera.walkingView(measure());
                const accepted = viewer.finish_walk_start(JSON.stringify({...view,pose}));
                if (accepted) routesActive=true;
                resolve(accepted ? info : null);
                return accepted;
              } catch(e) { reject(e); return false; }
            },
          });
        } catch(e) {
          if (!dead && walking === owner) viewer.cancel_walk_start();
          reject(e);
        }
      });
    },
    stopWalking() {
      verify();
      camera.cancelWalkMotion();
      if (walking) viewer.stop_walking();
    },
    getWalkState() { verify(); return walking?.last ?? null; },
    onWalk(callback) {
      verify();
      if (typeof callback !== 'function') throw new TypeError('expected a walking callback');
      walkListeners.add(callback);
      return () => walkListeners.delete(callback);
    },
    setTime(date) {
      verify();
      if (Object.prototype.toString.call(date) !== '[object Date]' || !Number.isFinite(date.getTime())) {
        throw new TypeError('time must be a valid Date');
      }
      time = date.toISOString();
    },
    setRoomLightSchedule(schedule) {
      verify();
      viewer.set_room_light_schedule(schedule === null ? undefined : encoded(schedule,'room light schedule'),time);
      roomModes = new Map();
      nextRoomModes = null;
      scheduleActive = schedule !== null;
    },
    roomLightStatus(id,date) {
      verify();
      if (typeof id !== 'string' || Object.prototype.toString.call(date) !== '[object Date]' || !Number.isFinite(date.getTime())) {
        throw new TypeError('expected a canonical room ID and a valid Date');
      }
      return scheduleActive ? viewer.scheduled_room_light(id,date.toISOString()) : 'unknown';
    },
    setRoomStates(states) {
      verify();
      if (Object.prototype.toString.call(states) !== '[object Map]') throw new TypeError('expected a room-state Map');
      const next = new Map();
      for (const [id,state] of states) {
        if (!modes.has(state)) throw new TypeError('room state must be lit, free or busy');
        const idx = roomIndex.get(id);
        if (idx !== undefined) next.set(idx,modes.get(state));
      }
      const target = nextRoomModes || roomModes;
      if (!scheduleActive && target.size === next.size && [...next].every(([id,s])=>target.get(id) === s)) return;
      scheduleActive = false;
      nextRoomModes = next;
    },
    setHidden(ids) {
      verify();
      if (!Array.isArray(ids) || !ids.every(id=>typeof id === 'string')) throw new TypeError('expected an array of building IDs');
      const next = new Set(ids.map(id=>buildingIndex.get(id)).filter(id=>id !== undefined));
      const target = nextHidden || hidden;
      if (target.size !== next.size || [...next].some(id=>!target.has(id))) nextHidden=next;
    },
    setGrade(grade) {
      verify();
      if (grade !== 'normal' && grade !== 'dark') throw new TypeError('grade must be normal or dark');
      const next = grade === 'dark';
      if (next !== dark) { dark=next; gradeDirty=true; }
    },
    setFlatten(scale) {
      verify();
      const next = unit(scale,'flatten scale');
      if (next !== flatten) { flatten=next; buildingViewDirty=true; }
    },
    setFade(amount) {
      verify();
      const next = unit(amount,'fade amount');
      if (next !== fade) { fade=next; buildingViewDirty=true; }
    },
    setRoutes(routes,chosen,style) {
      verify();
      if (!Array.isArray(routes) || !Number.isSafeInteger(chosen) || chosen < 0
          || (routes.length && chosen >= routes.length)) throw new TypeError('expected routes and a chosen route index');
      viewer.set_routes(JSON.stringify({routes,chosen,style}));
      routesActive = routes.length > 0;
    },
    setFloor(floor) {
      verify();
      if (floor !== null && (!floor || typeof floor !== 'object')) throw new TypeError('expected a floor or null');
      viewer.set_floor(JSON.stringify(floor));
    },
    setFloorView(lift,lid,baseM) {
      verify();
      unit(lift,'floor lift'); unit(lid,'floor lid');
      if (baseM !== undefined && (!Number.isFinite(baseM) || baseM < 0)) throw new RangeError('invalid floor base');
      viewer.set_floor_view(lift,lid,baseM);
    },
    floorRoomHeight() { verify(); return viewer.floor_room_height() ?? null; },
    buildingBaseHeight(id) {
      verify();
      if (typeof id !== 'string') throw new TypeError('expected a building ID');
      return viewer.building_base_height(id) ?? null;
    },
    buildingTop(id) {
      verify();
      if (typeof id !== 'string') throw new TypeError('expected a building ID');
      const index = buildingIndex.get(id);
      if (index === undefined) return null;
      const point = viewer.building_top(index);
      return point == null ? null : Array.from(point);
    },
    setHighlight(id) {
      verify();
      if (id !== null && !buildingIndex.has(id) && !roomIndex.has(id)) return false;
      if (id !== highlight) { highlight=id; changedHighlight=true; }
      return true;
    },
    pick(x,y) {
      verify();
      const {cssW,cssH} = measure();
      if (!Number.isFinite(x) || !Number.isFinite(y) || !drawnJSON
          || x < 0 || y < 0 || x >= cssW || y >= cssH) return noHit();
      return JSON.parse(viewer.pick_entity(drawnJSON,x/cssW,y/cssH));
    },
    project(point) {
      verify();
      if (Array.isArray(point) && point.length === 2) {
        const z = camera.api.groundHeight(point);
        if (z === null) return null;
        point = [...point,z];
      }
      prepare();
      const p = toScreen(geoScenePoint(point,origin));
      return p ? {x:p[0],y:p[1],depthM:p[2]} : null;
    },
    visible: labelDepth.visible,
    onFrame(callback) {
      verify();
      if (typeof callback !== 'function') throw new TypeError('expected a frame callback');
      listeners.add(callback);
      if (lastStats) callback(lastStats);
      return () => listeners.delete(callback);
    },
    dispose,
  };
  return {api,
    initial() { draw(env.now(),true); },
    start(firstFrameMs) {
      // attach() already fenced and presented the eager frame. Fetch a needed
      // palette now, before app callbacks or a second full draw delay the wire.
      first=firstFrameMs;
      if (drawnJSON) detail.request(drawnJSON);
      notify(env.now()); requestId=env.raf(draw);
    },
    dispose};
}
