import {attach, type EntityId} from '../web/twinview.js';

async function roomHost(canvas: HTMLCanvasElement, excluded: readonly EntityId[]) {
  const r = await attach(canvas,{manifestUrl:'data/manifest.json',packUrl:'data/twin.pack',transparentSky:true});
  r.setHidden(excluded);
  r.setFlatten(.14);
  r.setFade(1);
  r.setGrade('dark');
  const visible: boolean[] = await r.visible([[118.93, 32.11, -16.5]] as const);
  void visible;
  // @ts-expect-error normal and dark are the only supported grades
  r.setGrade('dusk');
  r.dispose();
}
void roomHost;
