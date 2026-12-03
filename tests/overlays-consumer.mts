import {attach} from '../web/twinview.js';
import type {FloorGeometry, FloorInput, RoutePoint, RouteStyle} from '../web/twinview.js';

declare const canvas: HTMLCanvasElement;
const renderer = await attach(canvas,{manifestUrl:'/manifest.json',packUrl:'/twin.pack'});
const exterior: RoutePoint = [118.923,32.1];
const indoor: RoutePoint = {position:[118.923,32.1002],level:2,heightM:-7.6,building:'room-test'};
const style: RouteStyle = {
  day: {line:'#1F6FEB',casing:'#FFFFFF',alternative:'#A9C7F7'},
  night: {line:'#5B9BFF',casing:'#141619',alternative:'#2F4A73'},
  widths: {line:[6,6],casing:[10,10],alternative:[6,6]},
};
renderer.setRoutes([[exterior,indoor]],0,style);
const plate = {
  type:'MultiPolygon',
  coordinates:[[[[118.923,32.1],[118.924,32.1],[118.924,32.11],[118.923,32.1]]]],
} as const satisfies FloorGeometry;
const floor: FloorInput = {building:'room-test',level:2,plate,cores:[{kind:'lift',geometry:plate}],
  rooms:[{id:'room-test/201',geometry:plate,color:'#6CC8B5'}]};
renderer.setFloor(floor);
renderer.setFloorView(.5,.5,3.4);
const altitude: number | null = renderer.floorRoomHeight();
const buildingBase: number | null = renderer.buildingBaseHeight(floor.building);
const room: string | null = renderer.pick(10,20).room;
renderer.setFloor(null);
renderer.setRoutes([],0);
export {altitude,buildingBase,room};
