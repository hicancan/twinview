import type {DeviceInput} from './input.js';
export type {DeviceInput, InputEvent, InputFrame, InputKey, InputSettings, JoystickSample,
  LookAngles, MapInputAction, ScreenXY, StickAxes, WalkInput} from './input.js';
export type EntityId = string;
export type LngLat = readonly [longitude: number, latitude: number];
/** Height is relative to the campus vertical datum, not above local ground. */
export type LngLatHeight = readonly [longitude: number, latitude: number, heightM: number];

export interface Camera {
  /** WGS84 [lng, lat] in degrees, centered on the packed terrain/water at this location. */
  center: LngLat;
  /** Continuous MapLibre Mercator zoom (512 CSS px at zoom zero). */
  zoom: number;
  /** Degrees clockwise from true north; 90 puts east at the top. */
  bearing: number;
  /** Pitch in degrees: 0 looks down, supported range 0..85. */
  pitch: number;
  /** Persistent optical inset, in CSS pixels. Omitted when every edge is 0. */
  padding?: CameraPadding;
}
export interface CameraPadding {
  top: number;
  right: number;
  bottom: number;
  left: number;
}
export interface CameraLimits {
  minZoom: number;
  maxZoom: number;
  minPitch: number;
  maxPitch: number;
}
export type PaddingOptions = number | Partial<CameraPadding>;
export type CameraUpdate = Omit<Partial<Camera>, 'padding'> & {padding?: PaddingOptions};
/** Metric height at the ground anchor; use zoom or height, not both. */
export type CameraDestination = CameraUpdate | (Omit<CameraUpdate, 'zoom'> & {
  zoom?: never;
  readonly heightAboveGroundM: number;
});
export type CameraAnimation = CameraDestination & {
  /** Milliseconds. 0 jumps. Default 500 for easeTo, path-dependent for flyTo. */
  duration?: number;
  /** Positive flyTo zoom curve, default 1.42. Larger values fly wider. */
  curve?: number;
  /** When true, animate even if prefers-reduced-motion is enabled. */
  essential?: boolean;
};
export interface CameraBoundsOptions {
  /** Additional CSS-pixel margins used only for fitting, not persisted. */
  padding?: PaddingOptions;
  bearing?: number;
  pitch?: number;
  maxZoom?: number;
}
export type CameraBounds = readonly [southwest: LngLat, northeast: LngLat];
export interface CameraMovement<T extends 'move' | 'moveend'> {
  type: T;
  camera: Camera;
}
export interface CameraClick {
  type: 'click';
  /** CSS pixels from the canvas's top-left. */
  point: {x: number; y: number};
  /** First terrain/water hit in the presented view; null for sky/outside coverage. */
  lngLat: LngLatHeight | null;
  /** Null for a sample injected by a host instead of the browser pointer. */
  originalEvent: PointerEvent | null;
}
export interface CameraEvents {
  move: CameraMovement<'move'>;
  moveend: CameraMovement<'moveend'>;
  click: CameraClick;
}

export type RoomState = 'lit' | 'free' | 'busy';
export type Grade = 'normal' | 'dark';
export interface PickResult {
  building: EntityId | null;
  /** Visible room in the open floor or an authored façade binding. */
  room: EntityId | null;
}
export type RoutePoint = LngLat | {
  readonly position: LngLat;
  /** Level 0 is outside; nonzero levels carry an explicit campus-datum height. */
  readonly level: number;
  readonly heightM: number;
  /** Canonical building for the caller's active-floor management. */
  readonly building?: EntityId;
};
export interface RoutePalette {
  line: string;
  casing: string;
  alternative: string;
}
export interface RouteStyle {
  /** Colors are sRGB #RRGGBB. The scene's actual solar time selects the set. */
  day: RoutePalette;
  night: RoutePalette;
  /** Widths in logical pixels at zoom 14 and 18. Values interpolate and clamp. */
  widths?: {
    line: readonly [number, number];
    casing: readonly [number, number];
    alternative: readonly [number, number];
  };
}
export type FloorGeometry =
  | { readonly type: 'Polygon'; readonly coordinates: readonly (readonly LngLat[])[] }
  | { readonly type: 'MultiPolygon'; readonly coordinates: readonly (readonly (readonly LngLat[])[])[] };
export interface FloorInput {
  building: EntityId;
  /** One-based model.json level. */
  level: number;
  plate: FloorGeometry;
  rooms: readonly { id: EntityId; geometry: FloorGeometry; color: string }[];
  cores: readonly { kind: string; geometry: FloorGeometry }[];
  /** Model.json building footprint and storey metadata; optional packed defaults. */
  shell?: FloorGeometry;
  heightM?: number;
  levels?: number;
  modelColor?: string;
  slabColor?: string;
  coreColor?: string;
}

export interface ProjectedPoint {
  x: number;
  y: number;
  /** Depth along the viewing axis, in the scene's metre frame. */
  depthM: number;
}
export interface FrameStats {
  readonly fps: number | null;
  readonly p95FrameMs: number | null;
  readonly sampleFrames: number;
  readonly backend: 'WebGPU' | 'WebGL2';
  readonly adapter: string;
  readonly variant: 'webgpu-only' | 'dual';
  readonly chunksLoaded: number;
  readonly chunksTotal: number;
  readonly packMode: 'range' | 'full';
  readonly packRequests: number;
  /** Decoded manifest and delivered pack bytes, not wire bytes. */
  readonly sceneBytes: number;
  readonly firstFrameMs: number;
  readonly firstDetailMs: number | null;
  readonly viewportCss: readonly [width: number, height: number];
  /** Internal raster size; does not change CSS, camera projection, or input coordinates. */
  readonly renderSize: readonly [width: number, height: number];
  readonly presentationSize: readonly [width: number, height: number];
  /** Render attachments, not total GPU/driver memory. */
  readonly renderTargetBytes: number | null;
  /** Measured browser frame arrival interval, independent from CPU build cost. */
  readonly frameIntervalMs: number | null;
  readonly frameBuildMs: number | null;
  /** Nominal presentation deadline; streaming also reserves guard time. */
  readonly frameBudgetMs: number | null;
  readonly detailResidency: Readonly<{
    residentCount: number; cpuBytes: number; gpuBytes: number; evictions: number;
    rejected: number; wireReservedBytes: number; inflightRequests: number;
  }> | null;
  readonly sceneTime: string;
  readonly error: string | null;
}

export interface AttachOptions {
  manifestUrl: string | URL;
  packUrl: string | URL;
  /** Default false. Make only the rendered background transparent, not geometry or reflections. */
  transparentSky?: boolean;
  /** Initial camera, applied before the eager first frame. */
  camera?: CameraUpdate;
  /** Partial camera limits. Defaults: zoom -2..28, pitch 0..85. */
  cameraLimits?: Partial<CameraLimits>;
  /** Authored walking sources loaded before the first frame. */
  walkWorld?: WalkWorldSources;
  /** Require a verified stance at eye height before presenting the first frame. */
  spawn?: WalkTarget | LngLat;
  /** Install pointer, wheel, keyboard input. Default true; false leaves input to the caller. */
  interactive?: boolean;
  /** Enabled by default; disable for fixed-raster comparison captures. */
  adaptiveResolution?: boolean;
}

/** A direct walk uses the current surface unless a nonzero level and its building are supplied. */
export interface WalkTarget {
  readonly position: LngLat;
  readonly level?: number;
  readonly building?: EntityId;
}
export type WalkSurface = {readonly kind: 'outdoors'} |
  {readonly kind: 'floor'; readonly level: number; readonly building: EntityId};
/** An explicit safe route start, in WGS84 and the scene's vertical datum. */
export interface WalkStart {
  readonly requested: LngLat;
  readonly position: LngLat;
  readonly heightM: number;
  readonly support: WalkSurface;
  readonly offsetM: number;
}
export type WalkStartAnimation = Omit<CameraAnimation, 'center' | 'curve'> & {heightAboveGroundM?: number};
export interface WalkSettings {
  eyeHeightM?: number;
  mapHeightM?: number;
  fieldOfViewDeg?: number;
  bodyRadiusM?: number;
  speedMS?: number;
  boostMS?: number;
  /** Opt in to continuous speed scaling from near-ground WASD/controller movement to aerial travel. */
  airNavigation?: boolean;
  accelerationMS2?: number;
  brakingMS2?: number;
  lookTimeS?: number;
  maximumGrade?: number;
  maximumStepM?: number;
  liftSpeedMS?: number;
}
export interface RegisteredRoomDoor {
  readonly floor: {readonly building: EntityId; readonly level: number};
  readonly room: EntityId;
  /** Two registered panel endpoints in campus-local metres. An inferred routing point is not a panel. */
  readonly ends: readonly [readonly [number, number], readonly [number, number]];
  readonly heightM: number;
}
/** Fields read from the canonical public entities.json. Other site fields are untouched. */
export interface WalkPublishedEntity {
  readonly id: EntityId;
  readonly kind: string;
  readonly parent?: EntityId;
  /** On kind "floor" only, the signed storey ordinal; zero is outdoors. */
  readonly levels?: number;
}
/** Unmodified public GeoJSON in WGS84 degrees, in longitude/latitude order. */
export type WalkPublishedGeometry =
  | {readonly type: 'Polygon'; readonly coordinates: readonly (readonly LngLat[])[]}
  | {readonly type: 'MultiPolygon'; readonly coordinates: readonly (readonly (readonly LngLat[])[])[]};
/** Broad GeoJSON declarations are accepted; the reader validates WalkPublishedGeometry. */
type WalkGeoJSONInput = {readonly type: string};
export interface WalkPublishedFloor {
  readonly level: number;
  readonly plate: WalkGeoJSONInput;
  readonly cores: readonly {readonly kind: string; readonly geometry: WalkGeoJSONInput}[];
  readonly rooms: readonly {readonly id: EntityId; readonly geometry: WalkGeoJSONInput}[];
}
export interface WalkPublishedModel {
  /** When included, the existing campus entity ID in the deployed model. */
  readonly campus?: EntityId;
  readonly buildings: readonly {readonly id: EntityId; readonly geometry: WalkGeoJSONInput}[];
  readonly floors: Readonly<Record<EntityId, WalkPublishedFloor>>;
}
export interface WalkPublishedNetwork {
  readonly format: 'wayfind-graph/2';
  /** Z is metres relative to the campus scene datum, not metres above local ground. */
  readonly nodes: readonly (readonly [longitude: number, latitude: number, level: number,
    heightM: number, building?: EntityId])[];
  readonly edges: readonly (readonly [from: number, to: number, metres: number,
    modes: number, name: number, kind: 'path' | 'door' | 'stairs' | 'lift'])[];
  readonly flags: {readonly walk: 1; readonly bike?: number; readonly steps?: number;
    readonly connector?: number; readonly public?: number};
}
export interface WalkWorldSources {
  /** Three public JSON files from the same campus generation; decoded or JSON text. */
  readonly entities: string | readonly WalkPublishedEntity[];
  readonly model: string | WalkPublishedModel;
  readonly network: string | WalkPublishedNetwork;
  readonly settings?: WalkSettings;
  readonly doors?: readonly RegisteredRoomDoor[];
  /** Optional supported location for resuming a session. Zoom still determines camera height. */
  readonly start?: WalkTarget;
}
export interface WalkWorldInfo {
  readonly floors: number;
  readonly usablePassages: number;
  readonly heldPassages: number;
}
export type WalkProgress =
  | {readonly phase: 'idle' | 'walking' | 'arrived' | 'blocked'}
  | {readonly phase: 'passage'; readonly via: 'door' | 'stairs' | 'lift'};
export interface WalkState {
  /** Physical support; null where the camera cannot descend to walking height. */
  readonly support: WalkSurface | null;
  readonly footM: readonly [number, number, number] | null;
  readonly eyeOverSupportM: number;
  readonly firstPersonWeight: number;
  readonly vignette: number;
  readonly progress: WalkProgress;
  readonly nextTurn: {readonly positionM: readonly [number, number, number]} | null;
}

export type RoomLightStatus = 'unknown' | 'dark' | 'lit';
/** Room IDs are authored canonical IDs; date keys and interval minutes are China Standard Time. */
export interface RoomLightSchedule {
  readonly schema: 'twinview-room-lights/1';
  readonly timezone: 'Asia/Shanghai';
  readonly rooms: readonly EntityId[];
  readonly days: Readonly<Record<string, {
    readonly occupied: Readonly<Record<EntityId, readonly (readonly [start: number, end: number])[]>>;
  }>>;
}

export interface Twinview {
  readonly input: DeviceInput;
  /** Supply authored support. No mode is set; zooming lowers the single camera. */
  setWalkWorld(sources: WalkWorldSources): WalkWorldInfo;
  setWalkWorld(sources: null): null;
  /** Place at eye height on verified support; false if that stance is unavailable. */
  spawnAt(target: WalkTarget | LngLat): boolean;
  /** Return false if a direct walk would cross a wall or unsupported surface. */
  walkTo(target: WalkTarget | LngLat): boolean;
  /** Follow from the existing physical position; never relocate to the route origin. */
  follow(path: readonly RoutePoint[], style?: RouteStyle): void;
  /**
   * Explicitly ease to the nearest verified stance on the original starting layer,
   * then follow the unmodified Wayfind path. Supply a near-ground zoom/pitch.
   * Resolves to null if no safe landing exists, a passage is active, or interrupted.
   * Calling follow() alone never performs this relocation.
   */
  startFollowing(path: readonly RoutePoint[], animation?: WalkStartAnimation, style?: RouteStyle): Promise<WalkStart | null>;
  stopWalking(): void;
  getWalkState(): WalkState | null;
  onWalk(callback: (state: WalkState) => void): () => void;
  readonly scene: Readonly<{
    buildings: readonly EntityId[];
    rooms: readonly EntityId[];
    origin: readonly [easting: number, northing: number];
  }>;
  /** Replace the current camera synchronously. This schedules no animation or fetch. */
  setCamera(camera: Camera): void;
  getCamera(): Camera;
  /** Update only the supplied fields. Padding is persistent; pass 0 to reset. */
  jumpTo(camera: CameraDestination): void;
  /** Resolve a metric ground-anchor height into a viewport-specific pose without moving. */
  cameraAtHeight(heightAboveGroundM: number, camera?: Omit<CameraUpdate, 'zoom'>): Camera;
  easeTo(camera: CameraAnimation): void;
  flyTo(camera: CameraAnimation): void;
  /** End animation and inertia at the current view and emit moveend once if moving. */
  stop(): void;
  /** Compute, but do not apply, a camera that fits the terrain inside the bounds. */
  cameraForBounds(bounds: CameraBounds, options?: CameraBoundsOptions): Camera | null;
  getCenter(): LngLat;
  getZoom(): number;
  getBearing(): number;
  getPitch(): number;
  getMinZoom(): number;
  getMaxZoom(): number;
  getMinPitch(): number;
  getMaxPitch(): number;
  setMinZoom(value: number): void;
  setMaxZoom(value: number): void;
  setMinPitch(value: number): void;
  setMaxPitch(value: number): void;
  /** Rotate and tilt by degrees, respecting the current bearing and pitch limits. */
  steer(turn: number, lean: number): void;
  /** Update viewport measurements immediately, in addition to automatic resize. */
  resize(): void;
  on<T extends keyof CameraEvents>(type: T, callback: (event: CameraEvents[T]) => void): () => void;
  off<T extends keyof CameraEvents>(type: T, callback: (event: CameraEvents[T]) => void): void;
  setTime(time: Date): void;
  /** Use a local or downloaded schedule; setTime drives it. Null clears the schedule and emission. */
  setRoomLightSchedule(schedule: RoomLightSchedule | string | null): void;
  roomLightStatus(room: EntityId, time: Date): RoomLightStatus;
  /** Replace all room states and stop automatic scheduling. Unknown IDs are ignored. */
  setRoomStates(states: ReadonlyMap<EntityId, RoomState>): void;
  /** Replace hidden canonical building IDs. Pass [] to show all. Unknown/room IDs are ignored. */
  setHidden(ids: readonly EntityId[]): void;
  /** Darker display grade only. Time still determines the sun, shadows and room lighting. */
  setGrade(grade: Grade): void;
  /** Building height multiplier in [0,1] relative to each base. Default 1. */
  setFlatten(scale: number): void;
  /** Blend building shading toward local ground, up to 72% at amount 1. Default 0. */
  setFade(amount: number): void;
  /** Replace the scene routes. Use [] and 0 to clear. Does not change the camera. */
  setRoutes(routes: readonly (readonly RoutePoint[])[], chosen: number, style?: RouteStyle): void;
  /** Open/replace a model.json floor. Null restores the canonical shell unless hidden explicitly. */
  setFloor(floor: FloorInput | null): void;
  /** Lift is normalized 0–1 (0–22 m); lid is opacity. Optional baseM animates between levels. */
  setFloorView(lift: number, lid: number, baseM?: number): void;
  /** Height for caller-owned room/cores labels, in campus-local metres. */
  floorRoomHeight(): number | null;
  buildingBaseHeight(id: EntityId): number | null;
  /** Roof-interior label anchor in the same WGS84/local-height coordinates as project and visible.
   * Uses the active packed geometry (coarse until detail arrives), follows flattening, and is
   * null for unknown, hidden, open-floor, or roofless buildings. Query again after streaming.
   */
  buildingTop(id: EntityId): LngLatHeight | null;
  /** Null clears. A noncanonical/unknown ID returns false without changing selection. */
  setHighlight(buildingOrRoom: EntityId | null): boolean;
  /** CSS pixels from the top-left of the caller's canvas, on the last presented view. */
  pick(x: number, y: number): PickResult;
  /** Latest camera, CSS pixels. Three-tuple height is metres relative to campus datum;
   * with two coordinates use the terrain/water height (null outside its coverage). */
  project(point: LngLatHeight | LngLat): ProjectedPoint | null;
  /** First terrain/water hit, or a fixed campus-local height plane when supplied.
   * Coordinates are CSS pixels; sky, clipping, and uncovered areas return null. */
  unproject(x: number, y: number, heightM?: number): LngLatHeight | null;
  /** Packed terrain/water elevation in metres relative to campus datum, or null outside coverage. */
  groundHeight(point: LngLat): number | null;
  /** Async visibility against the last drawn depth at dispatch. Same spatial convention as project.
   *  Results follow input order; occluded, offscreen and behind-camera points are false.
   *  Up to 4,096 points per call, batched across callers without per-point GPU readback.
   */
  visible(points: readonly LngLatHeight[]): Promise<boolean[]>;
  /** Animation-frame cadence, including streaming; returns an unsubscribe function. */
  onFrame(callback: (stats: FrameStats) => void): () => void;
  /** Stop frames/requests and free the native viewer. An existing canvas context remains. */
  dispose(): void;
}

/** Requires a dedicated HTMLCanvasElement with no pre-existing rendering context. */
export function attach(canvas: HTMLCanvasElement, options: AttachOptions): Promise<Twinview>;
