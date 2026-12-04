/** All screen positions are local logical CSS pixels; positive x right, y down. */
export type ScreenXY = readonly [x: number, y: number];
/** Normalized [right, forward/up], both in [-1,1]. */
export type StickAxes = readonly [right: number, forward: number];
/** Degrees [turn right, look up] applied once. */
export type LookAngles = readonly [turn: number, lean: number];
export type InputKey = 'KeyW' | 'KeyA' | 'KeyS' | 'KeyD' | 'ArrowUp' | 'ArrowLeft' |
  'ArrowDown' | 'ArrowRight' | 'KeyQ' | 'KeyE' | 'PageUp' | 'PageDown' |
  'ShiftLeft' | 'ShiftRight' | 'ZoomIn' | 'ZoomOut';

export type InputEvent =
  | {type:'pointer'; id:number; device:'mouse'|'touch'|'pen'; phase:'down'|'move'|'up'|'cancel';
      point:ScreenXY; modifiers?:{rotate?:boolean;shift?:boolean}; token?:number}
  | {type:'relativeLook'; delta:ScreenXY}
  | {type:'scroll'; kind:'wheel'|'trackpadPan'|'trackpadPinch'; point:ScreenXY; delta:ScreenXY}
  | {type:'key'; key:InputKey; pressed:boolean}
  | {type:'controller'; moveAxis:StickAxes; lookAxis:StickAxes; boost?:boolean}
  | {type:'virtual'; moveAxis:StickAxes; lookDegrees:LookAngles; boost?:boolean}
  | {type:'orientation'; sample:LookAngles|null}
  | {type:'cancel'};

export type MapInputAction =
  | {type:'transform'; before:ScreenXY|null; after:ScreenXY|null;
      zoomDelta:number; bearingDelta:number; pitchDelta:number}
  | {type:'click'; point:ScreenXY; token:number};

export interface WalkInput {
  moveAxis: StickAxes;
  lookDegrees: LookAngles;
  boost: boolean;
  /** One-shot. The walking model validates the next reachable floor or connector. */
  floorStep: -1 | 0 | 1;
  /** Ask the walking model to resolve a support surface at this point. */
  groundTap: ScreenXY | null;
}
export interface JoystickSample {
  origin: ScreenXY;
  point: ScreenXY;
  moveAxis: StickAxes;
  weight: number;
}
export interface InputFrame {
  map: readonly MapInputAction[];
  walk: WalkInput;
  /** Unweighted WASD/controller intent used by opted-in air navigation; omitted when neutral. */
  travelAxis?: StickAxes;
  /** Numeric coordinates only; the host draws any control. */
  joystick: JoystickSample | null;
  active: boolean;
  pending: boolean;
  interrupted: boolean;
}

export interface InputSettings {
  tapRadiusPx: number;
  doubleTapRadiusPx: number;
  doubleTapMs: number;
  doubleTapZoom: number;
  singleFingerZoomPerPx: number;
  singleFingerZoomReversed: boolean;
  wheelZoomPerPx: number;
  trackpadPinchPerPx: number;
  trackpadPanScale: number;
  pinchScale: number;
  rotateScale: number;
  pitchDegPerPx: number;
  mouseOrbitDegPerPx: number;
  northSnapDeg: number;
  northReleaseDeg: number;
  /** Zero disables inertia. */
  inertiaMs: number;
  flingMaxPxS: number;
  flingMinPxS: number;
  flingEndPxS: number;
  flingSampleMs: number;
  mouseLookDegPerPx: number;
  touchLookDegPerPx: number;
  joystickRadiusPx: number;
  joystickDeadZone: number;
  gamepadMoveDeadZone: number;
  gamepadLookDeadZone: number;
  gamepadLookDegS: number;
  gamepadResponse: number;
  gyroGain: number;
  gyroDeadZoneDeg: number;
}

export interface DeviceInput {
  getSettings(): InputSettings;
  configure(settings: Partial<InputSettings>): void;
  /** Set a browser fallback for plain wheel events; Ctrl+wheel always means trackpad pinch. */
  setWheelInterpretation(policy: 'auto'|'wheel'|'trackpad'): void;
  /** Same monotonic millisecond clock as performance.now(). Omit to use the current time. */
  push(event: InputEvent, timestamp?: number): boolean;
  onInput(callback: (frame: InputFrame) => void): () => void;
  /** Supply the current camera height's weight in [0,1]. null returns to the default overhead-only input.
   * This does not change or animate the camera. */
  setHeightSource(source: (()=>number)|null): void;
  /** Smooth height influence over the camera's own transition range, not a mode switch. */
  weightFromHeight(eyeM: number, walkAtM: number, mapAtM: number): number;
  /** Only from a trusted user gesture. Resolves false if denied or unsupported. */
  requestPointerLock(): Promise<boolean>;
  releasePointerLock(): void;
  /** Start/stop reading orientation, asking system permission on platforms requiring it. */
  enableGyroscope(enabled: boolean): Promise<boolean>;
}
