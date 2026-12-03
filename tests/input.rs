use glam::DVec2;
use serde::Deserialize;
use twinview::{
    camera::{CameraLimits, CameraModel, CameraPadding, CameraPose, Viewport},
    input::{
        first_person_weight_from_height, screen_sticks, InputContext, InputController, InputEvent,
        InputFrame, InputSettings, Key, MapAction, PointerDevice, PointerModifiers, PointerPhase,
        ScrollKind,
    },
    terrain::Terrain,
};
const UI: [f64; 2] = [800., 600.];

fn context(weight: f64, bearing: f64) -> InputContext {
    InputContext {
        viewport: UI,
        bearing,
        first_person_weight: weight,
    }
}
fn pointer(id: u32, device: PointerDevice, phase: PointerPhase, x: f64, y: f64) -> InputEvent {
    InputEvent::Pointer {
        id,
        device,
        phase,
        point: [x, y],
        modifiers: PointerModifiers::default(),
        token: 0,
    }
}
fn touch(id: u32, phase: PointerPhase, x: f64, y: f64) -> InputEvent {
    pointer(id, PointerDevice::Touch, phase, x, y)
}
fn sample(
    input: &mut InputController,
    events: impl IntoIterator<Item = (f64, InputEvent)>,
    time: f64,
    w: f64,
    bearing: f64,
) -> InputFrame {
    for (t, e) in events {
        assert!(input.push(e, t));
    }
    input.frame(context(w, bearing), time)
}
fn expect(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() <= tol, "{a} != {b} (tolerance {tol})");
}
fn turns(actions: &[MapAction]) -> f64 {
    actions
        .iter()
        .filter_map(|e| match e {
            MapAction::Transform { bearing_delta, .. } => Some(*bearing_delta),
            _ => None,
        })
        .sum()
}
fn zooms(actions: &[MapAction]) -> f64 {
    actions
        .iter()
        .filter_map(|e| match e {
            MapAction::Transform { zoom_delta, .. } => Some(*zoom_delta),
            _ => None,
        })
        .sum()
}
fn shift(actions: &[MapAction]) -> DVec2 {
    actions
        .iter()
        .filter_map(|e| match e {
            MapAction::Transform {
                before: Some(a),
                after: Some(b),
                ..
            } => Some(DVec2::from_array(*b) - DVec2::from_array(*a)),
            _ => None,
        })
        .sum()
}
fn setup_ground() -> Terrain {
    let p = |x, y| [x, y, -14. + x * 0.035 - y * 0.021];
    let [a, b, c, d] = [
        p(-1200., -1200.),
        p(1200., -1200.),
        p(1200., 1200.),
        p(-1200., 1200.),
    ];
    Terrain::from_triangles([[a, b, c], [a, c, d]])
}

#[test]
fn shared_touch_trace_pins_a_real_sloping_ground_coordinate() {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Replay {
        viewport: [f64; 2],
        events: Vec<Record>,
        frames: Vec<f64>,
        ground_anchor: [f64; 2],
        expected_zoom_delta: f64,
    }
    #[derive(Deserialize)]
    struct Record {
        time: f64,
        event: InputEvent,
    }
    let trace: Replay = serde_json::from_str(include_str!("input-replay.json")).unwrap();
    let mut input = InputController::default();
    for record in trace.events {
        assert!(input.push(record.event, record.time));
    }
    let t = setup_ground();
    let model = CameraModel::new([682095.93, 3554259.07], &t).unwrap();
    let vp = Viewport::pixels(trace.viewport[0] as u32, trace.viewport[1] as u32);
    let limits = CameraLimits::default();
    let start = CameraPose {
        center: model.lng_lat([0., 0.]).unwrap(),
        zoom: 18.5,
        bearing: 28.,
        pitch: 51.,
        padding: CameraPadding::default(),
    };
    let a = model.scene_camera(&start, vp).unwrap();
    let ground = model.unproject(&a, vp, trace.ground_anchor, None).unwrap();
    assert!(ground[2] < -10.);
    let mut pose = start;
    let mut final_frame = InputFrame::default();
    for time in trace.frames {
        final_frame = input.frame(
            InputContext {
                viewport: trace.viewport,
                ..context(0., pose.bearing)
            },
            time,
        );
        for action in &final_frame.map {
            pose = action.apply(&model, &pose, vp, limits).unwrap();
        }
    }
    expect(pose.zoom - start.zoom, trace.expected_zoom_delta, 1e-12);
    let b = model.scene_camera(&pose, vp).unwrap();
    let p = model.project(&b, vp, ground).unwrap();
    let error = (DVec2::new(p.x, p.y) - DVec2::from_array(trace.ground_anchor)).length();
    assert!(error < 0.045 && !final_frame.active);
    eprintln!(
        "terrain pinch zoom {:.9}, anchor {:.6} CSS px, surface {:.3} m",
        pose.zoom - start.zoom,
        error,
        ground[2]
    );
}

#[test]
fn coast_depends_on_elapsed_time_not_frame_count_and_cancels_cleanly() {
    fn drive(steps: &[f64]) -> DVec2 {
        let mut c = InputController::default();
        let first = sample(
            &mut c,
            [
                (0., touch(1, PointerPhase::Down, 110., 330.)),
                (24., touch(1, PointerPhase::Move, 138., 341.)),
                (54., touch(1, PointerPhase::Move, 178., 350.)),
                (60., touch(1, PointerPhase::Up, 178., 350.)),
            ],
            60.,
            0.,
            0.,
        );
        assert_eq!(shift(&first.map), DVec2::new(68., 20.));
        let mut coast = DVec2::ZERO;
        for &ms in steps {
            coast += shift(&c.frame(context(0., 0.), ms).map);
        }
        assert!(coast.length() > 60.);
        assert!(c.push(InputEvent::Cancel, 240.));
        assert!(!c.frame(context(0., 0.), 240.).active);
        coast
    }
    let six: Vec<_> = (1..=6).map(|i| 60. + f64::from(i) * 30.).collect();
    let twelve: Vec<_> = (1..=12).map(|i| 60. + f64::from(i) * 15.).collect();
    let a = drive(&six);
    let b = drive(&twelve);
    expect((a - b).length(), 0., 1e-9);
    eprintln!(
        "180 ms coast x {:.3} px, y {:.3} px at both frame intervals",
        a.x, a.y
    );
}

#[test]
fn dual_touch_distinguishes_rotation_hysteresis_and_parallel_tilt() {
    let mut c = InputController::default();
    let a = sample(
        &mut c,
        [
            (0., touch(1, PointerPhase::Down, 100., 200.)),
            (1., touch(2, PointerPhase::Down, 220., 200.)),
        ],
        1.,
        0.,
        8.,
    );
    assert!(a.map.is_empty());
    let angle = |d: f64| {
        let r = d.to_radians();
        [100. + 120. * r.cos(), 200. + 120. * r.sin()]
    };
    let p = angle(7.);
    let first = sample(
        &mut c,
        [(16., touch(2, PointerPhase::Move, p[0], p[1]))],
        16.,
        0.,
        8.,
    );
    expect(turns(&first.map), -8., 1e-9);
    let p = angle(14.);
    let held = sample(
        &mut c,
        [(28., touch(2, PointerPhase::Move, p[0], p[1]))],
        28.,
        0.,
        0.,
    );
    expect(turns(&held.map), 0., 1e-9);
    let p = angle(25.);
    let release = sample(
        &mut c,
        [(38., touch(2, PointerPhase::Move, p[0], p[1]))],
        38.,
        0.,
        0.,
    );
    expect(turns(&release.map), -17., 1e-9);
    c.reset();
    let pitch = sample(
        &mut c,
        [
            (50., touch(1, PointerPhase::Down, 100., 340.)),
            (51., touch(2, PointerPhase::Down, 260., 340.)),
            (65., touch(1, PointerPhase::Move, 100., 295.)),
            (65., touch(2, PointerPhase::Move, 260., 293.)),
        ],
        65.,
        0.,
        0.,
    );
    assert!(matches!(
        &pitch.map[..],
        [MapAction::Transform {
            pitch_delta: 23.,
            before: None,
            ..
        }]
    ));
    expect(zooms(&pitch.map), 0., 1e-8);
}

#[test]
fn double_tap_and_double_tap_drag_have_tunable_direction() {
    let cycle = |drag: bool, reverse: bool| {
        let mut c = InputController::new(InputSettings {
            single_finger_zoom_reversed: reverse,
            ..Default::default()
        })
        .unwrap();
        let a = sample(
            &mut c,
            [
                (0., touch(1, PointerPhase::Down, 300., 330.)),
                (30., touch(1, PointerPhase::Up, 300., 330.)),
            ],
            31.,
            0.,
            0.,
        );
        assert!(matches!(&a.map[..], [MapAction::Click { .. }]));
        let target = if drag { 250. } else { 330. };
        let mut events = vec![(180., touch(2, PointerPhase::Down, 300., 330.))];
        if drag {
            events.push((205., touch(2, PointerPhase::Move, 300., target)));
        }
        events.push((233., touch(2, PointerPhase::Up, 300., target)));
        sample(&mut c, events, 235., 0., 0.)
    };
    expect(zooms(&cycle(false, false).map), 1., 1e-12);
    expect(zooms(&cycle(true, false).map), 0.72, 1e-12);
    expect(zooms(&cycle(true, true).map), -0.72, 1e-12);
}

#[test]
fn pointer_locked_mouse_and_keyboard_share_walk_weight_and_floor_actions() {
    let mut c = InputController::default();
    let key = |t, key, pressed| (t, InputEvent::Key { key, pressed });
    let walking = sample(
        &mut c,
        [
            (4., InputEvent::RelativeLook { delta: [50., -25.] }),
            key(5., Key::KeyW, true),
            key(6., Key::KeyD, true),
            key(6., Key::ShiftLeft, true),
            key(7., Key::KeyE, true),
        ],
        8.,
        1.,
        0.,
    );
    assert!(walking.map.is_empty());
    expect(walking.walk.move_axis[0], 1. / 2_f64.sqrt(), 1e-9);
    expect(walking.walk.move_axis[1], 1. / 2_f64.sqrt(), 1e-9);
    assert_eq!(walking.walk.look_degrees, [8., 4.]);
    assert!(walking.walk.boost);
    assert_eq!(walking.walk.floor_step, 1);
    let half = first_person_weight_from_height(10.8, 1.6, 20.);
    let repeated = sample(
        &mut c,
        [key(10., Key::KeyE, true), key(10., Key::ShiftLeft, false)],
        11.,
        half,
        0.,
    );
    expect(half, 0.5, 1e-12);
    expect(repeated.walk.move_axis[1], half / 2_f64.sqrt(), 1e-9);
    assert_eq!(repeated.walk.floor_step, 0);
    assert!(!repeated.walk.boost);
    let down = sample(&mut c, [key(16., Key::PageDown, true)], 17., half, 0.);
    assert_eq!(down.walk.floor_step, -1);
    assert_eq!(first_person_weight_from_height(1.6, 1.6, 20.), 1.);
    assert_eq!(first_person_weight_from_height(20., 1.6, 20.), 0.);
    assert_eq!(first_person_weight_from_height(f64::NAN, 1.6, 20.), 0.);
}

#[test]
fn thumb_stick_look_tap_and_deliberate_exit_pinch_at_walk_height() {
    let mut c = InputController::default();
    let walking = sample(
        &mut c,
        [
            (0., touch(3, PointerPhase::Down, 110., 450.)),
            (1., touch(4, PointerPhase::Down, 640., 440.)),
            (30., touch(3, PointerPhase::Move, 120., 395.)),
            (30., touch(4, PointerPhase::Move, 670., 430.)),
        ],
        30.,
        1.,
        0.,
    );
    assert!(walking.map.is_empty());
    assert!(walking.walk.move_axis[1] > 0.9 && walking.walk.move_axis[0] > 0.);
    assert_eq!(walking.walk.look_degrees, [5.7, 1.9]);
    let joy = walking.joystick.unwrap();
    assert_eq!(joy.origin, [110., 450.]);
    assert_eq!(joy.weight, 1.);
    let exit = sample(
        &mut c,
        [
            (42., touch(3, PointerPhase::Move, 300., 395.)),
            (42., touch(4, PointerPhase::Move, 495., 430.)),
        ],
        42.,
        1.,
        0.,
    );
    assert!(zooms(&exit.map) < -1.);
    assert_eq!(exit.walk.move_axis, [0., 0.]);
    assert_eq!(exit.walk.look_degrees, [0., 0.]);
    assert_eq!(exit.joystick, None);
    c.reset();
    let tap = sample(
        &mut c,
        [
            (45., touch(4, PointerPhase::Down, 430., 464.)),
            (61., touch(4, PointerPhase::Up, 430., 464.)),
        ],
        62.,
        1.,
        0.,
    );
    assert_eq!(tap.walk.ground_tap, Some([430., 464.]));
    assert!(tap.map.is_empty());
}

#[test]
fn controller_deadzone_rate_sensor_wrap_and_unplug_are_independent() {
    let mut c = InputController::default();
    assert_eq!(
        screen_sticks([0.2, -0.4, 0.6, 0.8], true),
        InputEvent::Controller {
            move_axis: [0.2, 0.4],
            look_axis: [0.6, -0.8],
            boost: true
        }
    );
    let pad = |m, l| InputEvent::Controller {
        move_axis: m,
        look_axis: l,
        boost: false,
    };
    let a = sample(&mut c, [(0., pad([0.1, 0.1], [0.05, 0.11]))], 0., 1., 0.);
    assert_eq!(a.walk.move_axis, [0., 0.]);
    assert_eq!(a.walk.look_degrees, [0., 0.]);
    let b = sample(&mut c, [(10., pad([1., 0.], [1., 0.]))], 20., 1., 0.);
    assert_eq!(b.walk.move_axis, [1., 0.]);
    expect(b.walk.look_degrees[0], 2.9, 1e-8);
    let c1 = sample(
        &mut c,
        [
            (26., pad([0., 0.], [0., 0.])),
            (
                27.,
                InputEvent::Orientation {
                    sample: Some([179., 5.]),
                },
            ),
            (
                28.,
                InputEvent::Orientation {
                    sample: Some([-179., 7.]),
                },
            ),
        ],
        29.,
        1.,
        0.,
    );
    assert_eq!(c1.walk.move_axis, [0., 0.]);
    expect(c1.walk.look_degrees[0], 1.44, 1e-8);
    expect(c1.walk.look_degrees[1], 1.44, 1e-8);
    let v = sample(
        &mut c,
        [(
            31.,
            InputEvent::Virtual {
                move_axis: [0., 0.55],
                look_degrees: [14., -8.],
                boost: true,
            },
        )],
        32.,
        0.5,
        0.,
    );
    assert_eq!(v.walk.move_axis, [0., 0.275]);
    assert_eq!(v.walk.look_degrees, [7., -4.]);
    assert!(v.walk.boost);
}

#[test]
fn wheel_and_trackpad_pan_disagree_only_in_intended_action() {
    let mut c = InputController::default();
    let event = |kind, delta| InputEvent::Scroll {
        kind,
        point: [244., 350.],
        delta,
    };
    let wheel = sample(
        &mut c,
        [(0., event(ScrollKind::Wheel, [0., -170.]))],
        1.,
        0.,
        0.,
    );
    expect(zooms(&wheel.map), 0.34, 1e-12);
    let pinch = sample(
        &mut c,
        [(10., event(ScrollKind::TrackpadPinch, [0., -48.]))],
        11.,
        0.,
        0.,
    );
    expect(zooms(&pinch.map), 0.576, 1e-12);
    let pan = sample(
        &mut c,
        [(20., event(ScrollKind::TrackpadPan, [12., 30.]))],
        21.,
        0.,
        0.,
    );
    expect(zooms(&pan.map), 0., 1e-12);
    assert_eq!(shift(&pan.map), DVec2::new(-12., -30.));
    let cool = c.frame(context(0., 0.), 140.);
    assert!(!cool.active);
}
