//! Device-independent input recognition. Both native and browser hosts submit logical
//! viewport pixels and a monotonic clock, then apply the same camera and walk intent.
use crate::camera::{CameraLimits, CameraModel, CameraPose, CameraUpdate, Viewport};
use anyhow::{ensure, Result};
use glam::DVec2;
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};

const MAX_EVENTS: usize = 512;
const MAX_FRAME_MS: f64 = 64.;
const WALK_MAJORITY: f64 = 0.5 - 1e-9;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InputSettings {
    pub tap_radius_px: f64,
    pub double_tap_radius_px: f64,
    pub double_tap_ms: f64,
    pub double_tap_zoom: f64,
    pub single_finger_zoom_per_px: f64,
    pub single_finger_zoom_reversed: bool,
    pub wheel_zoom_per_px: f64,
    pub trackpad_pinch_per_px: f64,
    pub trackpad_pan_scale: f64,
    pub pinch_scale: f64,
    pub rotate_scale: f64,
    pub pitch_deg_per_px: f64,
    pub mouse_orbit_deg_per_px: f64,
    pub north_snap_deg: f64,
    pub north_release_deg: f64,
    pub inertia_ms: f64,
    pub fling_max_px_s: f64,
    pub fling_min_px_s: f64,
    pub fling_end_px_s: f64,
    pub fling_sample_ms: f64,
    pub mouse_look_deg_per_px: f64,
    pub touch_look_deg_per_px: f64,
    pub joystick_radius_px: f64,
    pub joystick_dead_zone: f64,
    pub gamepad_move_dead_zone: f64,
    pub gamepad_look_dead_zone: f64,
    pub gamepad_look_deg_s: f64,
    pub gamepad_response: f64,
    pub gyro_gain: f64,
    pub gyro_dead_zone_deg: f64,
}
impl Default for InputSettings {
    fn default() -> Self {
        Self {
            tap_radius_px: 4.,
            double_tap_radius_px: 26.,
            double_tap_ms: 320.,
            double_tap_zoom: 1.,
            single_finger_zoom_per_px: 0.009,
            single_finger_zoom_reversed: false,
            wheel_zoom_per_px: 0.002,
            trackpad_pinch_per_px: 0.012,
            trackpad_pan_scale: 1.,
            pinch_scale: 1.,
            rotate_scale: 1.,
            pitch_deg_per_px: 0.5,
            mouse_orbit_deg_per_px: 0.8,
            north_snap_deg: 5.,
            north_release_deg: 10.,
            inertia_ms: 180.,
            fling_max_px_s: 2200.,
            fling_min_px_s: 90.,
            fling_end_px_s: 15.,
            fling_sample_ms: 140.,
            mouse_look_deg_per_px: 0.16,
            touch_look_deg_per_px: 0.19,
            joystick_radius_px: 56.,
            joystick_dead_zone: 0.12,
            gamepad_move_dead_zone: 0.20,
            gamepad_look_dead_zone: 0.23,
            gamepad_look_deg_s: 145.,
            gamepad_response: 1.6,
            gyro_gain: 0.72,
            gyro_dead_zone_deg: 0.12,
        }
    }
}
impl InputSettings {
    pub fn check(self) -> Result<()> {
        let positive = [
            self.tap_radius_px,
            self.double_tap_radius_px,
            self.double_tap_ms,
            self.double_tap_zoom,
            self.single_finger_zoom_per_px,
            self.wheel_zoom_per_px,
            self.trackpad_pinch_per_px,
            self.trackpad_pan_scale,
            self.pinch_scale,
            self.rotate_scale,
            self.pitch_deg_per_px,
            self.mouse_orbit_deg_per_px,
            self.fling_max_px_s,
            self.fling_min_px_s,
            self.fling_end_px_s,
            self.fling_sample_ms,
            self.mouse_look_deg_per_px,
            self.touch_look_deg_per_px,
            self.joystick_radius_px,
            self.gamepad_look_deg_s,
            self.gamepad_response,
        ];
        ensure!(
            positive
                .iter()
                .all(|x| x.is_finite() && (1e-6..=10000.).contains(x)),
            "invalid positive input tuning"
        );
        ensure!(
            [
                self.joystick_dead_zone,
                self.gamepad_move_dead_zone,
                self.gamepad_look_dead_zone
            ]
            .iter()
            .all(|x| (0. ..1.).contains(x)),
            "stick dead zones must be in [0,1)"
        );
        ensure!(
            (0. ..=2000.).contains(&self.inertia_ms)
                && (0. ..=45.).contains(&self.north_snap_deg)
                && (self.north_snap_deg..=60.).contains(&self.north_release_deg)
                && (0. ..=8.).contains(&self.gyro_gain)
                && (0. ..=30.).contains(&self.gyro_dead_zone_deg)
                && self.fling_end_px_s <= self.fling_min_px_s
                && self.fling_min_px_s <= self.fling_max_px_s,
            "invalid input tuning range"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputContext {
    /// View-local logical dimensions; not framebuffer pixels.
    pub viewport: [f64; 2],
    pub bearing: f64,
    /// Read each frame from the same camera's height over its current support surface.
    pub first_person_weight: f64,
}

/// Height thresholds belong to the camera, not an independent input mode.
pub fn first_person_weight_from_height(eye_m: f64, walk_at_m: f64, map_at_m: f64) -> f64 {
    if ![eye_m, walk_at_m, map_at_m].iter().all(|v| v.is_finite()) || map_at_m <= walk_at_m {
        return 0.;
    }
    let t = ((eye_m - walk_at_m) / (map_at_m - walk_at_m)).clamp(0., 1.);
    1. - t * t * (3. - 2. * t)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PointerDevice {
    Mouse,
    Touch,
    Pen,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PointerPhase {
    Down,
    Move,
    Up,
    Cancel,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PointerModifiers {
    pub rotate: bool,
    pub shift: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ScrollKind {
    Wheel,
    TrackpadPan,
    TrackpadPinch,
}
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Deserialize, Serialize)]
pub enum Key {
    KeyW,
    KeyA,
    KeyS,
    KeyD,
    ArrowUp,
    ArrowLeft,
    ArrowDown,
    ArrowRight,
    KeyQ,
    KeyE,
    PageUp,
    PageDown,
    ShiftLeft,
    ShiftRight,
    ZoomIn,
    ZoomOut,
}
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum InputEvent {
    Pointer {
        id: u32,
        device: PointerDevice,
        phase: PointerPhase,
        point: [f64; 2],
        #[serde(default)]
        modifiers: PointerModifiers,
        #[serde(default)]
        token: u32,
    },
    /// Pointer lock/relative devices report logical pixel deltas, positive right/down.
    RelativeLook {
        delta: [f64; 2],
    },
    Scroll {
        kind: ScrollKind,
        point: [f64; 2],
        delta: [f64; 2],
    },
    Key {
        key: Key,
        pressed: bool,
    },
    /// Joystick axes are right and forward/up, in [-1,1]. Zero the sample on disconnect.
    Controller {
        move_axis: [f64; 2],
        look_axis: [f64; 2],
        #[serde(default)]
        boost: bool,
    },
    /// Numeric input for an externally drawn joystick/controls; no internal widget.
    Virtual {
        move_axis: [f64; 2],
        look_degrees: [f64; 2],
        #[serde(default)]
        boost: bool,
    },
    /// Relative-facing sensor source expressed as absolute samples in degrees;
    /// positive yaw turns right and positive pitch looks up. Null re-centers.
    Orientation {
        sample: Option<[f64; 2]>,
    },
    Cancel,
}
/// Convert a standard pad with screen-positive Y (Android joystick events
/// and the browser standard mapping) into the shared right/forward convention.
pub fn screen_sticks([x, y, z, rz]: [f64; 4], boost: bool) -> InputEvent {
    InputEvent::Controller {
        move_axis: [x, -y],
        look_axis: [z, -rz],
        boost,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MapAction {
    Transform {
        before: Option<[f64; 2]>,
        after: Option<[f64; 2]>,
        zoom_delta: f64,
        bearing_delta: f64,
        pitch_delta: f64,
    },
    Click {
        point: [f64; 2],
        token: u32,
    },
}
impl MapAction {
    /// Feed a numeric action into the existing terrain-anchored camera, no surface or second camera needed.
    pub fn apply(
        self,
        model: &CameraModel<'_>,
        from: &CameraPose,
        viewport: Viewport,
        limits: CameraLimits,
    ) -> Result<CameraPose> {
        let Self::Transform {
            before,
            after,
            zoom_delta,
            bearing_delta,
            pitch_delta,
        } = self
        else {
            return Ok(*from);
        };
        let to = from.updated(
            CameraUpdate {
                zoom: Some(from.zoom + zoom_delta),
                bearing: Some(from.bearing + bearing_delta),
                pitch: Some(from.pitch + pitch_delta),
                ..Default::default()
            },
            limits,
        )?;
        match (before, after) {
            (Some(a), Some(b)) => model.anchored(from, &to, viewport, a, b),
            _ => Ok(to),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WalkInput {
    /// [right, forward], normalized to a unit disk.
    pub move_axis: [f64; 2],
    /// [turn right, look up], degrees to apply once this frame.
    pub look_degrees: [f64; 2],
    pub boost: bool,
    /// One-shot floor action; choose the next traversable floor in the walking model.
    pub floor_step: i8,
    /// Logical-pixel destination; walking model resolves support elevation and route.
    pub ground_tap: Option<[f64; 2]>,
}
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JoystickSample {
    pub origin: [f64; 2],
    pub point: [f64; 2],
    pub move_axis: [f64; 2],
    pub weight: f64,
}
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputFrame {
    pub map: Vec<MapAction>,
    pub walk: WalkInput,
    /// Unweighted WASD/controller travel intent; arrows and touch retain map semantics.
    /// Only a host opting into continuous ground/air navigation consumes it.
    #[serde(default, skip_serializing_if = "zero_travel")]
    pub travel_axis: [f64; 2],
    pub joystick: Option<JoystickSample>,
    pub active: bool,
    /// A capture/replay may contain samples scheduled after this frame.
    pub pending: bool,
    /// New user input should interrupt the current animation once.
    pub interrupted: bool,
}

fn zero_travel(v: &[f64; 2]) -> bool {
    *v == [0., 0.]
}

#[derive(Clone, Copy)]
struct Contact {
    id: u32,
    device: PointerDevice,
    modifiers: PointerModifiers,
    start: DVec2,
    last: DVec2,
    current: DVec2,
    started: f64,
    moved: bool,
    multi: bool,
    quick: bool,
}
#[derive(Clone, Copy)]
struct Tap {
    device: PointerDevice,
    point: DVec2,
    time: f64,
}
#[derive(Clone, Copy)]
struct Coast {
    point: DVec2,
    velocity: DVec2,
    since: f64,
}
#[derive(Clone, Copy, PartialEq)]
enum Pair {
    Undecided,
    Pitch,
    Transform,
    ExitZoom,
}
#[derive(Clone, Copy, Default)]
struct Sticks {
    move_axis: DVec2,
    look_axis: DVec2,
    boost: bool,
}

pub struct InputController {
    settings: InputSettings,
    queue: VecDeque<(f64, InputEvent)>,
    contacts: Vec<Contact>,
    keys: HashSet<Key>,
    samples: VecDeque<(f64, DVec2)>,
    tap: Option<Tap>,
    coast: Option<Coast>,
    pair: Pair,
    north: Option<f64>,
    snapped: bool,
    wheel_until: f64,
    controller: Sticks,
    virtual_stick: Sticks,
    gyro: Option<DVec2>,
    processed: Option<f64>,
    last_enqueue: Option<f64>,
}
impl Default for InputController {
    fn default() -> Self {
        Self::new(InputSettings::default()).expect("default input tuning")
    }
}
impl InputController {
    pub fn new(settings: InputSettings) -> Result<Self> {
        settings.check()?;
        Ok(Self {
            settings,
            queue: VecDeque::new(),
            contacts: Vec::with_capacity(2),
            keys: HashSet::new(),
            samples: VecDeque::new(),
            tap: None,
            coast: None,
            pair: Pair::Undecided,
            north: None,
            snapped: false,
            wheel_until: 0.,
            controller: Sticks::default(),
            virtual_stick: Sticks::default(),
            gyro: None,
            processed: None,
            last_enqueue: None,
        })
    }
    pub fn settings(&self) -> InputSettings {
        self.settings
    }
    pub fn configure(&mut self, settings: InputSettings) -> Result<()> {
        settings.check()?;
        self.settings = settings;
        if settings.inertia_ms == 0. {
            self.coast = None;
        }
        Ok(())
    }
    pub fn reset(&mut self) {
        self.queue.clear();
        self.last_enqueue = self.processed;
        self.clear_devices();
    }
    fn clear_devices(&mut self) {
        self.contacts.clear();
        self.keys.clear();
        self.tap = None;
        self.coast = None;
        self.reset_pair();
        self.wheel_until = 0.;
        self.controller = Sticks::default();
        self.virtual_stick = Sticks::default();
        self.gyro = None;
    }
    fn reset_pair(&mut self) {
        self.samples.clear();
        self.pair = Pair::Undecided;
        self.north = None;
        self.snapped = false;
    }
    /// Reject invalid samples, and bound work even if a device floods the host.
    /// A full buffer prefers preserving structural and release events.
    pub fn push(&mut self, event: InputEvent, at_ms: f64) -> bool {
        let finite = |v: [f64; 2]| v.iter().all(|x| x.is_finite() && x.abs() <= 1e6);
        if !at_ms.is_finite()
            || at_ms < 0.
            || !match event {
                InputEvent::Pointer { point, .. } => finite(point),
                InputEvent::RelativeLook { delta } => finite(delta),
                InputEvent::Scroll { point, delta, .. } => finite(point) && finite(delta),
                InputEvent::Controller {
                    move_axis,
                    look_axis,
                    ..
                } => finite(move_axis) && finite(look_axis),
                InputEvent::Virtual {
                    move_axis,
                    look_degrees,
                    ..
                } => finite(move_axis) && finite(look_degrees),
                InputEvent::Orientation { sample } => sample.is_none_or(finite),
                _ => true,
            }
        {
            return false;
        }
        let replaceable = |e: InputEvent| {
            matches!(
                e,
                InputEvent::Pointer {
                    phase: PointerPhase::Move,
                    ..
                } | InputEvent::RelativeLook { .. }
                    | InputEvent::Scroll { .. }
                    | InputEvent::Orientation { sample: Some(_) }
                    | InputEvent::Controller { .. }
            )
        };
        if self.queue.len() == MAX_EVENTS {
            if let Some(i) = self.queue.iter().position(|(_, e)| replaceable(*e)) {
                self.queue.remove(i);
            } else if replaceable(event) {
                return false;
            } else {
                self.reset();
            }
        }
        let time = at_ms
            .max(self.last_enqueue.unwrap_or(at_ms))
            .max(self.processed.unwrap_or(at_ms));
        self.last_enqueue = Some(time);
        self.queue.push_back((time, event));
        true
    }
    pub fn frame(&mut self, mut context: InputContext, at_ms: f64) -> InputFrame {
        if !at_ms.is_finite()
            || !context.bearing.is_finite()
            || !context.viewport.iter().all(|x| x.is_finite() && *x >= 1.)
        {
            return InputFrame::default();
        }
        let now = at_ms.max(self.processed.unwrap_or(at_ms));
        let dt = (now - self.processed.unwrap_or(now)).clamp(0., MAX_FRAME_MS);
        self.processed = Some(now);
        context.first_person_weight = if context.first_person_weight.is_finite() {
            context.first_person_weight.clamp(0., 1.)
        } else {
            0.
        };
        let mut out = InputFrame::default();
        while self.queue.front().is_some_and(|(t, _)| *t <= now) {
            let (t, event) = self.queue.pop_front().unwrap();
            self.handle(event, t, context, &mut out);
        }
        self.flush(context, &mut out);
        self.fling(now, context, &mut out);
        self.walk_frame(context, dt, &mut out);
        out.active =
            self.contacts.iter().any(|p| p.moved) || self.coast.is_some() || self.wheel_until > now;
        out
    }
    fn handle(
        &mut self,
        event: InputEvent,
        time: f64,
        context: InputContext,
        out: &mut InputFrame,
    ) {
        let w = context.first_person_weight;
        match event {
            InputEvent::Pointer {
                id,
                device,
                phase,
                point,
                modifiers,
                token,
            } => {
                let at = DVec2::from_array(point);
                match phase {
                    PointerPhase::Down => self.down(id, device, at, modifiers, time, context, out),
                    PointerPhase::Move => self.moved(id, at, time),
                    PointerPhase::Up | PointerPhase::Cancel => {
                        self.up(id, at, time, token, phase == PointerPhase::Up, context, out)
                    }
                }
            }
            InputEvent::Scroll { kind, point, delta } => {
                self.coast = None;
                self.tap = None;
                self.wheel_until = time + 100.;
                out.interrupted = true;
                let p = DVec2::from_array(point);
                match kind {
                    ScrollKind::Wheel | ScrollKind::TrackpadPinch => {
                        let speed = if kind == ScrollKind::Wheel {
                            self.settings.wheel_zoom_per_px
                        } else {
                            self.settings.trackpad_pinch_per_px
                        };
                        transform(
                            out,
                            Some((p, p)),
                            (-delta[1] * speed).clamp(-1.75, 1.75),
                            0.,
                            0.,
                        );
                    }
                    ScrollKind::TrackpadPan => transform(
                        out,
                        Some((
                            p,
                            p - DVec2::from_array(delta)
                                * self.settings.trackpad_pan_scale
                                * (1. - w),
                        )),
                        0.,
                        0.,
                        0.,
                    ),
                }
            }
            InputEvent::Key { key, pressed } => {
                let edge = if pressed {
                    self.keys.insert(key)
                } else {
                    self.keys.remove(&key);
                    return;
                };
                let shift = self.shifted();
                let center = DVec2::from_array(context.viewport) * 0.5;
                let arrow = match key {
                    Key::ArrowLeft => Some(DVec2::new(-60., 0.)),
                    Key::ArrowRight => Some(DVec2::new(60., 0.)),
                    Key::ArrowUp => Some(DVec2::new(0., -60.)),
                    Key::ArrowDown => Some(DVec2::new(0., 60.)),
                    _ => None,
                };
                if let Some(d) = arrow.filter(|_| w < WALK_MAJORITY) {
                    out.interrupted = true;
                    if shift {
                        transform(out, None, 0., d.x * 0.1 * (1. - w), -d.y * 0.1 * (1. - w));
                    } else {
                        transform(out, Some((center, center - d * (1. - w))), 0., 0., 0.);
                    }
                }
                if matches!(key, Key::ZoomIn | Key::ZoomOut) {
                    out.interrupted = true;
                    let zoom = if key == Key::ZoomIn { 1. } else { -1. };
                    transform(out, Some((center, center)), zoom, 0., 0.);
                }
                if edge && w >= WALK_MAJORITY {
                    let mut steps = out.walk.floor_step;
                    if matches!(key, Key::KeyE | Key::PageUp) {
                        steps += 1;
                    }
                    if matches!(key, Key::KeyQ | Key::PageDown) {
                        steps -= 1;
                    }
                    out.walk.floor_step = steps.clamp(-1, 1);
                }
            }
            InputEvent::RelativeLook { delta } => look(
                out,
                DVec2::from_array(delta),
                self.settings.mouse_look_deg_per_px * w,
            ),
            InputEvent::Controller {
                move_axis,
                look_axis,
                boost,
            } => {
                self.controller = Sticks {
                    move_axis: unit(DVec2::from_array(move_axis)),
                    look_axis: unit(DVec2::from_array(look_axis)),
                    boost,
                };
            }
            InputEvent::Virtual {
                move_axis,
                look_degrees,
                boost,
            } => {
                self.virtual_stick.move_axis = unit(DVec2::from_array(move_axis));
                self.virtual_stick.boost = boost;
                add_look(
                    out,
                    DVec2::from_array(look_degrees).clamp_length_max(120.) * w,
                );
            }
            InputEvent::Orientation { sample } => {
                let next = sample.map(DVec2::from_array);
                if let (Some(a), Some(b)) = (self.gyro, next) {
                    let d = DVec2::new(wrap(b.x - a.x), wrap(b.y - a.y));
                    if d.length() >= self.settings.gyro_dead_zone_deg {
                        add_look(out, d.clamp_length_max(35.) * self.settings.gyro_gain * w);
                        self.gyro = next;
                    }
                } else {
                    self.gyro = next;
                }
            }
            InputEvent::Cancel => {
                self.clear_devices();
                *out = InputFrame::default();
            }
        }
    }
    fn down(
        &mut self,
        id: u32,
        device: PointerDevice,
        at: DVec2,
        modifiers: PointerModifiers,
        t: f64,
        context: InputContext,
        out: &mut InputFrame,
    ) {
        if self.contacts.iter().any(|p| p.id == id)
            || self.contacts.len() >= 2
            || (!self.contacts.is_empty()
                && (device != PointerDevice::Touch
                    || self.contacts[0].device != PointerDevice::Touch))
        {
            return;
        }
        self.flush(context, out);
        self.coast = None;
        out.interrupted = true;
        let quick = self.contacts.is_empty()
            && !modifiers.rotate
            && self.tap.is_some_and(|previous| {
                previous.device == device
                    && t - previous.time <= self.settings.double_tap_ms
                    && (at - previous.point).length() <= self.settings.double_tap_radius_px
                    && context.first_person_weight < WALK_MAJORITY
            });
        let multi = !self.contacts.is_empty();
        if multi {
            self.contacts[0].multi = true;
            self.tap = None;
        }
        self.contacts.push(Contact {
            id,
            device,
            modifiers,
            start: at,
            last: at,
            current: at,
            started: t,
            moved: false,
            multi,
            quick,
        });
        self.reset_pair();
        if !multi {
            self.record(t, at);
        }
    }
    fn moved(&mut self, id: u32, at: DVec2, t: f64) {
        let single = self.contacts.len() == 1;
        let Some(p) = self.contacts.iter_mut().find(|p| p.id == id) else {
            return;
        };
        if p.current != at {
            p.current = at;
            if single && !p.modifiers.rotate {
                self.record(t, at);
            }
        }
    }
    fn up(
        &mut self,
        id: u32,
        at: DVec2,
        t: f64,
        token: u32,
        released: bool,
        context: InputContext,
        out: &mut InputFrame,
    ) {
        if !self.contacts.iter().any(|p| p.id == id) {
            return;
        }
        if released {
            self.moved(id, at, t);
            self.flush(context, out);
        }
        let index = self.contacts.iter().position(|p| p.id == id).unwrap();
        let p = self.contacts.remove(index);
        if released && self.contacts.is_empty() {
            if !p.moved && !p.multi && !p.modifiers.rotate && inside(at, context.viewport) {
                if p.quick {
                    self.tap = None;
                    transform(
                        out,
                        Some((at, at)),
                        self.settings.double_tap_zoom * (if p.modifiers.shift { -1. } else { 1. }),
                        0.,
                        0.,
                    );
                } else if context.first_person_weight >= WALK_MAJORITY
                    && p.device == PointerDevice::Touch
                {
                    self.tap = None;
                    if t - p.started < self.settings.double_tap_ms * 1.55 {
                        out.walk.ground_tap = Some(at.to_array());
                    }
                } else {
                    self.tap = Some(Tap {
                        device: p.device,
                        point: at,
                        time: t,
                    });
                    out.map.push(MapAction::Click {
                        point: at.to_array(),
                        token,
                    });
                }
            } else if !p.quick
                && !p.multi
                && !p.modifiers.rotate
                && self.settings.inertia_ms > 0.
                && context.first_person_weight < 0.65
                && self.samples.len() > 1
            {
                let (ta, a) = self.samples[0];
                let &(tb, b) = self.samples.back().unwrap();
                if t - tb <= self.settings.fling_sample_ms && tb > ta {
                    let velocity = ((b - a) * (1000. / (tb - ta)))
                        .clamp_length_max(self.settings.fling_max_px_s);
                    if velocity.length() >= self.settings.fling_min_px_s {
                        self.coast = Some(Coast {
                            point: at,
                            velocity,
                            since: t,
                        });
                    }
                }
            }
        }
        self.reset_pair();
        if let Some(last) = self.contacts.first_mut() {
            last.last = last.current;
            last.start = last.current;
            let current = last.current;
            self.record(t, current);
        }
    }
    fn record(&mut self, time: f64, p: DVec2) {
        if self.samples.back().is_some_and(|(t, _)| *t == time) {
            self.samples.pop_back();
        }
        self.samples.push_back((time, p));
        while self.samples.len() > 16
            || self
                .samples
                .front()
                .is_some_and(|(t, _)| time - t > self.settings.fling_sample_ms)
        {
            self.samples.pop_front();
        }
    }
    fn flush(&mut self, context: InputContext, out: &mut InputFrame) {
        let n = self.contacts.len();
        if n == 0 || self.contacts.iter().all(|p| p.current == p.last) {
            return;
        }
        let w = context.first_person_weight;
        let map = 1. - w;
        if n == 1 {
            let p = &mut self.contacts[0];
            if !p.moved && (p.current - p.start).length() < self.settings.tap_radius_px {
                return;
            }
            p.moved = true;
            let d = p.current - p.last;
            if p.quick && p.device == PointerDevice::Touch {
                let sign = if self.settings.single_finger_zoom_reversed {
                    1.
                } else {
                    -1.
                };
                transform(
                    out,
                    Some((p.start, p.start)),
                    d.y * sign * self.settings.single_finger_zoom_per_px,
                    0.,
                    0.,
                );
            } else {
                if p.modifiers.rotate && p.device != PointerDevice::Touch {
                    let center = DVec2::from_array(context.viewport) * 0.5;
                    let turn = if (p.last.y - center.y).abs() > 100. {
                        angle(
                            DVec2::new(p.last.x - center.x, p.current.y - center.y),
                            p.current - center,
                        )
                    } else {
                        d.x * self.settings.mouse_orbit_deg_per_px
                            * (if p.current.y < center.y { -1. } else { 1. })
                    };
                    transform(
                        out,
                        None,
                        0.,
                        turn * map,
                        -d.y * self.settings.pitch_deg_per_px * map,
                    );
                } else {
                    transform(out, Some((p.last, p.last + d * map)), 0., 0., 0.);
                }
                if p.device != PointerDevice::Touch || p.start.x >= context.viewport[0] * 0.5 {
                    let gain = if p.device == PointerDevice::Touch {
                        self.settings.touch_look_deg_per_px
                    } else {
                        self.settings.mouse_look_deg_per_px
                    };
                    look(out, d, gain * w);
                }
            }
            p.last = p.current;
            return;
        }
        let (a, b) = (self.contacts[0], self.contacts[1]);
        let old = b.last - a.last;
        let next = b.current - a.current;
        let from = (a.last + b.last) * 0.5;
        let to = (a.current + b.current) * 0.5;
        let da = a.current - a.last;
        let db = b.current - b.last;
        let span = old.length() >= 12. && next.length() >= 12.;
        let zoom = if span {
            (next.length() / old.length()).log2()
        } else {
            0.
        };
        let turn = if span { angle(next, old) } else { 0. };
        if self.pair == Pair::Undecided {
            if (a.current - a.start)
                .length()
                .max((b.current - b.start).length())
                < self.settings.tap_radius_px
            {
                return;
            }
            if w >= WALK_MAJORITY {
                // Two independently positioned thumbs can move at once. Require
                // genuine opposition along the contact span to request altitude.
                let line = old.normalize_or_zero();
                let [sa, sb] = [scalar(da, line), scalar(db, line)];
                if zoom.abs() >= 0.13 && sa * sb < 0. && sa.abs() > 4. && sb.abs() > 4. {
                    self.pair = Pair::ExitZoom;
                }
            } else if old.y.abs() < old.x.abs()
                && da.y * db.y > 0.
                && da.y.abs() > da.x.abs() * 1.15
                && db.y.abs() > db.x.abs() * 1.15
                && (da.y - db.y).abs() < (5_f64).max((to.y - from.y).abs() * 0.8)
                && turn.abs() < 8.
                && zoom.abs() < 0.14
            {
                self.pair = Pair::Pitch;
            } else {
                self.pair = Pair::Transform;
            }
        }
        match self.pair {
            Pair::ExitZoom => transform(
                out,
                Some((from, to)),
                zoom * self.settings.pinch_scale,
                0.,
                0.,
            ),
            Pair::Pitch => transform(
                out,
                None,
                0.,
                0.,
                -(to.y - from.y) * self.settings.pitch_deg_per_px * map,
            ),
            Pair::Transform => {
                // North snap accumulates unsnapped intent, not displayed yaw;
                // crossing the larger release threshold cannot get stuck.
                let mut bearing = 0.;
                if turn.abs() > 1e-7 {
                    let raw = wrap(
                        self.north.unwrap_or(context.bearing)
                            + turn * self.settings.rotate_scale * map,
                    );
                    self.north = Some(raw);
                    let threshold = if self.snapped {
                        self.settings.north_release_deg
                    } else {
                        self.settings.north_snap_deg
                    };
                    self.snapped = self.settings.north_snap_deg > 0. && raw.abs() <= threshold;
                    let displayed = if self.snapped { 0. } else { raw };
                    let before = context.bearing
                        + out
                            .map
                            .iter()
                            .filter_map(|action| match action {
                                MapAction::Transform { bearing_delta, .. } => Some(*bearing_delta),
                                _ => None,
                            })
                            .sum::<f64>();
                    bearing = wrap(displayed - before);
                }
                transform(
                    out,
                    Some((from, from + (to - from) * map)),
                    zoom * self.settings.pinch_scale,
                    bearing,
                    0.,
                );
            }
            Pair::Undecided => {
                for p in [a, b] {
                    if p.start.x >= context.viewport[0] * 0.5 {
                        look(
                            out,
                            p.current - p.last,
                            self.settings.touch_look_deg_per_px * w,
                        );
                    }
                }
            }
        }
        for p in &mut self.contacts {
            p.moved = true;
            p.last = p.current;
        }
    }
    fn fling(&mut self, now: f64, context: InputContext, out: &mut InputFrame) {
        let Some(mut f) = self.coast else { return };
        if self.settings.inertia_ms == 0. || context.first_person_weight >= 0.65 {
            self.coast = None;
            return;
        }
        let dt = (now - f.since).clamp(0., MAX_FRAME_MS);
        let fade = (-dt / self.settings.inertia_ms).exp();
        let move_by = f.velocity
            * (self.settings.inertia_ms / 1000.)
            * (1. - fade)
            * (1. - context.first_person_weight);
        f.velocity *= fade;
        f.since = now;
        transform(out, Some((f.point, f.point + move_by)), 0., 0., 0.);
        self.coast = (f.velocity.length() >= self.settings.fling_end_px_s).then_some(f);
    }
    fn shifted(&self) -> bool {
        self.keys.contains(&Key::ShiftLeft) || self.keys.contains(&Key::ShiftRight)
    }
    fn walk_frame(&self, context: InputContext, dt: f64, out: &mut InputFrame) {
        let w = context.first_person_weight;
        let key = |a| f64::from(self.keys.contains(&a));
        let pad = dead_zone(
            self.controller.move_axis,
            self.settings.gamepad_move_dead_zone,
            self.settings.gamepad_response,
        );
        let keyboard = DVec2::new(
            key(Key::KeyD) - key(Key::KeyA),
            key(Key::KeyW) - key(Key::KeyS),
        );
        out.travel_axis = unit(keyboard + pad + self.virtual_stick.move_axis).to_array();
        let boost = self.shifted() || self.controller.boost || self.virtual_stick.boost;
        if w <= 0. {
            out.walk.boost = boost && out.travel_axis != [0., 0.];
            return;
        }
        let k = |a, b| f64::from(self.keys.contains(&a) || self.keys.contains(&b));
        let keys = DVec2::new(
            k(Key::KeyD, Key::ArrowRight) - k(Key::KeyA, Key::ArrowLeft),
            k(Key::KeyW, Key::ArrowUp) - k(Key::KeyS, Key::ArrowDown),
        );
        let pad_look = dead_zone(
            self.controller.look_axis,
            self.settings.gamepad_look_dead_zone,
            self.settings.gamepad_response,
        );
        let mut axes = keys + pad + self.virtual_stick.move_axis;
        if self.pair != Pair::ExitZoom {
            if let Some(p) = self.contacts.iter().find(|p| {
                p.device == PointerDevice::Touch
                    && !p.quick
                    && p.start.x < context.viewport[0] * 0.5
            }) {
                let d = (p.current - p.start) / self.settings.joystick_radius_px;
                let v = dead_zone(DVec2::new(d.x, -d.y), self.settings.joystick_dead_zone, 1.);
                axes += v;
                out.joystick = Some(JoystickSample {
                    origin: p.start.to_array(),
                    point: (p.start + unit(d) * self.settings.joystick_radius_px).to_array(),
                    move_axis: (v * w).to_array(),
                    weight: w,
                });
            }
        }
        out.walk.move_axis = (unit(axes) * w).to_array();
        out.walk.boost = boost;
        add_look(
            out,
            pad_look * (dt / 1000.) * self.settings.gamepad_look_deg_s * w,
        );
    }
}
fn inside(at: DVec2, [w, h]: [f64; 2]) -> bool {
    at.x >= 0. && at.y >= 0. && at.x < w && at.y < h
}
fn angle(a: DVec2, b: DVec2) -> f64 {
    a.perp_dot(b).atan2(scalar(a, b)).to_degrees()
}
fn scalar(a: DVec2, b: DVec2) -> f64 {
    a.x * b.x + a.y * b.y
}
fn wrap(n: f64) -> f64 {
    (n + 180.).rem_euclid(360.) - 180.
}
fn unit(n: DVec2) -> DVec2 {
    n.clamp_length_max(1.)
}
fn dead_zone(v: DVec2, d: f64, power: f64) -> DVec2 {
    let r = v.length();
    if r <= d {
        DVec2::ZERO
    } else {
        v / r * ((r.min(1.) - d) / (1. - d)).powf(power)
    }
}
fn look(out: &mut InputFrame, d: DVec2, gain: f64) {
    add_look(out, DVec2::new(d.x, -d.y) * gain);
}
fn add_look(out: &mut InputFrame, d: DVec2) {
    out.walk.look_degrees = (DVec2::from_array(out.walk.look_degrees) + d).to_array();
}
fn transform(
    out: &mut InputFrame,
    anchor: Option<(DVec2, DVec2)>,
    zoom: f64,
    bearing: f64,
    pitch: f64,
) {
    if zoom == 0. && bearing == 0. && pitch == 0. && anchor.is_none_or(|(a, b)| a == b) {
        return;
    }
    let (before, after) = anchor.map_or((None, None), |(a, b)| {
        (Some(a.to_array()), Some(b.to_array()))
    });
    out.map.push(MapAction::Transform {
        before,
        after,
        zoom_delta: zoom,
        bearing_delta: bearing,
        pitch_delta: pitch,
    });
}
