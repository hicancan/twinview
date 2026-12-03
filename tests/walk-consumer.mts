import type {Twinview, WalkWorldSources, WalkState, RoutePoint} from '../web/twinview.js';

const support: WalkWorldSources = {entities: [{id:'example',kind:'campus'}], model: {campus:'example',buildings:[],floors:{}}, network:'{"format":"wayfind-graph/2"}',
  settings:{eyeHeightM:1.6,fieldOfViewDeg:75}};
declare const view: Twinview;
declare const path: readonly RoutePoint[];
// Existing consumer declarations can pass the parsed files without recasting
// entities or narrowing its more general GeoJSON annotation beforehand.
interface Place {
  id: string; kind: string; parent?: string; levels?: number; names: string[];
}
interface CampusModel {
  buildings: {id: string; geometry: Geometry; height: number}[];
  floors: Record<string, {level: number; plate: Geometry;
    cores: {kind: string; geometry: Geometry}[]; rooms: {id: string; geometry: Geometry}[]}>;
  context: {geometry: Geometry}[];
}
type Geometry = {type: 'Polygon' | 'MultiPolygon' | 'Point'; coordinates: number[] | number[][][]};
interface GraphData {
  format: 'wayfind-graph/2';
  nodes: [number, number, number, number, string?][];
  edges: [number, number, number, number, number, 'path' | 'door' | 'stairs' | 'lift'][];
  flags: {walk: 1; bike: 2; steps: 4; connector: 8; public?: 16};
  targets: Record<string, number[]>;
}
declare const published: {entities: Place[]; model: CampusModel; network: GraphData};
view.setWalkWorld(published);
const coverage=view.setWalkWorld(support);
const decoded: WalkWorldSources = {...support, network:{format:'wayfind-graph/2',
  nodes:[[118.93,32.11,0,-16],[118.93,32.11,-1,-19,'example']],
  edges:[[0,1,3,1,0,'stairs']],flags:{walk:1,bike:2}}};
view.setWalkWorld(decoded);
// @ts-expect-error indoor is author-only, not a second runtime source.
view.setWalkWorld({...support, indoor:{}});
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
