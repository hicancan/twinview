import type {Twinview, WalkWorldSources, WalkState, RoutePoint} from '../web/twinview.js';

const support: WalkWorldSources = {entities: [], indoor: {}, network:'{"format":"wayfind-graph/2"}',
  settings:{eyeHeightM:1.6,fieldOfViewDeg:75}};
declare const view: Twinview;
declare const path: readonly RoutePoint[];
const coverage=view.setWalkWorld(support);
const passes:number=coverage.usablePassages;
const stop = view.onWalk((state:WalkState)=>{
  if (state.support?.kind==='floor') state.support.building.toUpperCase();
  if (state.progress.phase==='passage') state.progress.via.toUpperCase();
});
view.walkTo([118.93,32.11]);
view.walkTo({position:[118.93,32.11],level:2,building:'example'});
view.follow(path);
view.stopWalking();
view.setWalkWorld(null);
stop();
