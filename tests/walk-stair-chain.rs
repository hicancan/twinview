use twinview::{
    camera::{CameraLimits, CameraModel, CameraPadding, CameraPose, Viewport},
    input::InputFrame,
    overlay::RoutePoint,
    terrain::Terrain,
    walk::{
        FloorKey, PassageKind, WalkConnection, WalkController, WalkCore, WalkFloor, WalkPolygon,
        WalkProgress, WalkSettings, WalkSite, WalkSurface, WalkTarget, WalkWorld,
    },
};
fn rect(a: [f64; 2], b: [f64; 2]) -> WalkPolygon {
    WalkPolygon(vec![vec![a, [b[0], a[1]], b, [a[0], b[1]]]])
}
fn terrain() -> Terrain {
    Terrain::from_triangles([
        [[-20., -20., 0.], [20., -20., 0.], [20., 20., 0.]],
        [[-20., -20., 0.], [20., 20., 0.], [-20., 20., 0.]],
    ])
}
fn key(level: i32) -> FloorKey {
    FloorKey {
        building: "stairs".into(),
        level,
    }
}
fn target(xy: [f64; 2], level: i32) -> WalkTarget {
    WalkTarget {
        xy,
        surface: WalkSurface::Floor(key(level)),
    }
}
fn key_of(s: &Option<WalkSurface>) -> Option<i32> {
    match s {
        Some(WalkSurface::Floor(k)) => Some(k.level),
        _ => None,
    }
}
fn floors(with_landing: bool) -> WalkWorld {
    let core = rect([6., 2.], [8., 4.]);
    let floors = (1..=3)
        .map(|level| WalkFloor {
            key: key(level),
            height_m: 3.6 * f64::from(level - 1),
            plate: vec![if level == 2 && !with_landing {
                core.clone()
            } else {
                rect([0., 0.], [10., 10.])
            }],
            obstacles: Vec::new(),
            cores: vec![WalkCore {
                kind: PassageKind::Stairs,
                shapes: vec![core.clone()],
            }],
        })
        .collect();
    let path = (1..=2)
        .map(|level| WalkConnection {
            from: target([6., 3.], level),
            to: target([6., 3.], level + 1),
            kind: PassageKind::Stairs,
        })
        .collect();
    WalkWorld::new(
        terrain(),
        WalkSite {
            floors,
            connectors: path,
            ..WalkSite::default()
        },
    )
    .unwrap()
}
fn run(
    with_landing: bool,
    duplicate: bool,
    stop: bool,
) -> (WalkProgress, Vec<i32>, Vec<usize>, usize) {
    let w = floors(with_landing);
    assert_eq!(w.usable_connections(), 2);
    let g = terrain();
    let m = CameraModel::new([500_000., 0.], &g).unwrap();
    let mut h = WalkController::new(WalkSettings::default()).unwrap();
    let start = [5.72, 3.];
    h.place(&w, &target(start, 1)).unwrap();
    let pt = |xy, level| RoutePoint::Level {
        position: m.lng_lat(xy).unwrap(),
        level,
        height_m: 3.6 * (level - 1) as f32,
        building: Some("stairs".into()),
    };
    let mut route = vec![pt(start, 1), pt([6., 3.], 1), pt([6., 3.], 2)];
    if duplicate {
        route.push(pt([6., 3.], 2));
    }
    route.extend([pt([6., 3.], 3), pt([2., 3.], 3)]);
    h.follow(&w, &m, route.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(h.guide(&w).unwrap().path).unwrap(),
        serde_json::to_value(route).unwrap()
    );
    let mut pose = CameraPose {
        center: m.lng_lat(start).unwrap(),
        zoom: 28.,
        bearing: 0.,
        pitch: 85.,
        padding: CameraPadding::default(),
    };
    let mut sequence = Vec::new();
    let mut cursor = Vec::new();
    let mut passes = 0;
    let mut prior = WalkProgress::Idle;
    for _ in 0..2500 {
        let f = h
            .input(
                &w,
                &m,
                pose,
                Viewport::pixels(960, 540),
                CameraLimits::default(),
                &InputFrame::default(),
                1. / 60.,
            )
            .unwrap();
        pose = f.pose;
        if let Some(level) = key_of(&f.support) {
            if sequence.last().copied() != Some(level) {
                sequence.push(level);
            }
        }
        if let Some(g) = h.guide(&w) {
            if cursor.last().copied() != Some(g.next_index) {
                cursor.push(g.next_index);
            }
        }
        if f.progress == WalkProgress::Passage(PassageKind::Stairs) && f.progress != prior {
            passes += 1;
            if stop && passes == 1 {
                h.stop();
            }
        }
        if matches!(f.progress, WalkProgress::Blocked | WalkProgress::Arrived)
            || (stop && passes > 0 && f.progress == WalkProgress::Idle)
        {
            return (f.progress, sequence, cursor, passes);
        }
        prior = f.progress;
    }
    panic!("typed stair did not reach a deterministic terminal state: {sequence:?} {cursor:?}");
}
#[test]
fn shared_landing_point_is_not_consumed_during_adjacent_typed_crossings() {
    for duplicate in [false, true] {
        let (progress, levels, cursor, _) = run(true, duplicate, false);
        assert_eq!(
            progress,
            WalkProgress::Arrived,
            "{duplicate} {levels:?} {cursor:?}"
        );
        assert_eq!(levels, [1, 2, 3]);
        assert!(cursor.contains(&if duplicate { 3 } else { 2 }));
    }
}
#[test]
fn cancel_completes_only_the_passage_in_progress() {
    let (progress, levels, _, passes) = run(true, false, true);
    assert_eq!(progress, WalkProgress::Idle);
    assert_eq!(levels, [1, 2]);
    assert_eq!(passes, 1);
}
#[test]
fn impossible_landing_never_arms_a_typed_passage() {
    let (progress, levels, _, passes) = run(false, false, false);
    assert_eq!(progress, WalkProgress::Blocked);
    assert_eq!(levels, [1]);
    assert_eq!(passes, 0);
}
