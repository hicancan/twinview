use twinview::{
    camera::{CameraLimits, CameraModel, CameraPadding, CameraPose, Viewport},
    input::InputFrame,
    overlay::RoutePoint,
    terrain::Terrain,
    walk::{
        FloorKey, WalkController, WalkFloor, WalkPolygon, WalkProgress, WalkSettings, WalkSite,
        WalkSurface, WalkTarget, WalkWorld,
    },
};

fn rect(a: [f64; 2], b: [f64; 2]) -> WalkPolygon {
    WalkPolygon(vec![vec![a, [b[0], a[1]], b, [a[0], b[1]]]])
}
fn slab(left: f32, right: f32, height: f32) -> [[[f32; 3]; 3]; 2] {
    let [a, b, c, d] = [
        [left, -20., height],
        [right, -20., height],
        [right, 20., height],
        [left, 20., height],
    ];
    [[a, b, c], [a, c, d]]
}
fn flat() -> Terrain {
    Terrain::from_triangles(slab(-20., 20., 0.))
}
fn dry(xy: [f64; 2]) -> WalkTarget {
    WalkTarget {
        xy,
        surface: WalkSurface::Outdoors,
    }
}
fn camera(model: &CameraModel<'_>, xy: [f64; 2], zoom: f64) -> CameraPose {
    CameraPose {
        center: model.lng_lat(xy).unwrap(),
        zoom,
        bearing: 91.,
        pitch: 85.,
        padding: CameraPadding::default(),
    }
}
const VP: Viewport = Viewport {
    width: 560.,
    height: 710.,
    render_width: 560,
    render_height: 710,
};

fn guide(model: &CameraModel<'_>, xy: [[f64; 2]; 2]) -> Vec<RoutePoint> {
    xy.map(|p| RoutePoint::Ground(model.lng_lat(p).unwrap()))
        .to_vec()
}

#[test]
fn explicit_anchor_is_smallest_valid_original_prefix_and_ordinary_follow_never_relocates() {
    let map = flat();
    let model = CameraModel::new([500_000., 0.], &map).unwrap();
    let world = WalkWorld::new(
        flat(),
        WalkSite {
            walls: vec![rect([-2., -3.], [0., 3.])],
            ..WalkSite::default()
        },
    )
    .unwrap();
    let mut c = WalkController::new(WalkSettings::default()).unwrap();
    c.place(&world, &dry([8., 1.])).unwrap();
    let route = guide(&model, [[0., 0.], [4., 0.]]);
    let pose = camera(&model, [8., 1.], 28.);
    c.follow(&world, &model, route.clone()).unwrap();
    let still = c
        .input(
            &world,
            &model,
            pose,
            VP,
            CameraLimits::default(),
            &InputFrame::default(),
            0.,
        )
        .unwrap();
    assert_eq!(still.foot_m, Some([8., 1., 0.]));
    c.stop();
    let plan = c
        .prepare_following(&world, &model, route.clone())
        .unwrap()
        .unwrap();
    assert_eq!(plan.start().requested, model.lng_lat([0., 0.]).unwrap());
    assert_eq!(plan.start().support, WalkSurface::Outdoors);
    assert!(
        (0.23999..0.241).contains(&plan.start().offset_m),
        "{:?}",
        plan.start()
    );
    let chosen = model.local_xy(plan.start().position).unwrap();
    assert!((0.23999..0.241).contains(&chosen[0]) && chosen[1].abs() < 0.00001);
    for x in [7., 5., 2., 0.5] {
        let preview = c
            .preview_following(&plan, &world, &model, camera(&model, [x, 0.], 28.), VP)
            .unwrap();
        assert!((f64::from(preview.position[0]) - x).abs() < 0.0001);
    }
    assert!(c.guide(&world).is_none());
    let still = c
        .input(
            &world,
            &model,
            pose,
            VP,
            CameraLimits::default(),
            &InputFrame::default(),
            0.,
        )
        .unwrap();
    assert_eq!(still.foot_m, Some([8., 1., 0.]));
    let mut pose = camera(&model, chosen, 28.);
    assert!(c.land_following(plan, &world, &model, pose, VP).unwrap());
    assert_eq!(
        serde_json::to_value(c.guide(&world).unwrap().path).unwrap(),
        serde_json::to_value(route).unwrap()
    );
    let f = c
        .input(
            &world,
            &model,
            pose,
            VP,
            CameraLimits::default(),
            &InputFrame::default(),
            0.,
        )
        .unwrap();
    assert!((f.foot_m.unwrap()[0] - chosen[0]).abs() < 1e-6);
    let mut terminal = f;
    for _ in 0..360 {
        let frame = c
            .input(
                &world,
                &model,
                pose,
                VP,
                CameraLimits::default(),
                &InputFrame::default(),
                1. / 60.,
            )
            .unwrap();
        pose = frame.pose;
        terminal = frame;
        if matches!(
            terminal.progress,
            WalkProgress::Arrived | WalkProgress::Blocked
        ) {
            break;
        }
    }
    assert_eq!(terminal.progress, WalkProgress::Arrived);
}

#[test]
fn never_search_through_wall_or_unsupported_curb_to_land() {
    let map = flat();
    let model = CameraModel::new([500_000., 0.], &map).unwrap();
    let c = WalkController::new(WalkSettings::default()).unwrap();
    // A nearest disc can stand after this thin wall, but its first guide
    // segment runs through the wall: a starting pose must not short-cut it.
    let walls = vec![rect([-3., -2.], [0., 2.]), rect([0.035, -2.], [0.07, 2.])];
    let blocked = WalkWorld::new(
        flat(),
        WalkSite {
            walls,
            ..WalkSite::default()
        },
    )
    .unwrap();
    assert!(c
        .prepare_following(&blocked, &model, guide(&model, [[0., 0.], [4., 0.]]))
        .unwrap()
        .is_none());
    let slope = WalkWorld::new(
        Terrain::from_triangles(
            slab(-20., 0.12, 0.)
                .into_iter()
                .chain(slab(0.12, 20., 0.083)),
        ),
        WalkSite {
            walls: vec![rect([-3., -2.], [0., 2.])],
            ..WalkSite::default()
        },
    )
    .unwrap();
    assert!(c
        .prepare_following(&slope, &model, guide(&model, [[0., 0.], [4., 0.]]))
        .unwrap()
        .is_none());
    let lake = WalkWorld::new(
        Terrain::from_triangles(slab(0.05, 20., 0.)),
        WalkSite::default(),
    )
    .unwrap();
    assert!(c
        .prepare_following(&lake, &model, guide(&model, [[0., 0.], [4., 0.]]))
        .unwrap()
        .is_none());
}

#[test]
fn landing_revalidates_matching_point_support_and_height_before_any_motion() {
    let map = flat();
    let model = CameraModel::new([500_000., 0.], &map).unwrap();
    let world = WalkWorld::new(flat(), WalkSite::default()).unwrap();
    let revised = WalkWorld::new(
        flat(),
        WalkSite {
            walls: vec![rect([-1., -2.], [2., 2.])],
            ..WalkSite::default()
        },
    )
    .unwrap();
    let mut c = WalkController::new(WalkSettings::default()).unwrap();
    c.place(&world, &dry([8., 1.])).unwrap();
    let route = guide(&model, [[0., 0.], [4., 0.]]);
    for (supported, pose) in [
        (&world, camera(&model, [1., 0.], 28.)),
        (&world, camera(&model, [0., 0.], 16.)),
        (&revised, camera(&model, [0., 0.], 28.)),
    ] {
        let plan = c
            .prepare_following(&world, &model, route.clone())
            .unwrap()
            .unwrap();
        assert_eq!(plan.start().offset_m, 0.);
        assert!(!c.land_following(plan, supported, &model, pose, VP).unwrap());
        assert!(c.guide(&world).is_none());
        let still = c
            .input(
                &world,
                &model,
                camera(&model, [8., 1.], 28.),
                VP,
                CameraLimits::default(),
                &InputFrame::default(),
                0.,
            )
            .unwrap();
        assert_eq!(still.foot_m, Some([8., 1., 0.]));
    }
}

#[test]
fn a_different_floor_is_only_selected_at_the_explicit_landing() {
    let map = flat();
    let model = CameraModel::new([500_000., 0.], &map).unwrap();
    let key = |level| FloorKey {
        building: "known".into(),
        level,
    };
    let world = WalkWorld::new(
        flat(),
        WalkSite {
            floors: [(1, 10.), (2, 13.)]
                .into_iter()
                .map(|(level, height_m)| WalkFloor {
                    key: key(level),
                    height_m,
                    plate: vec![rect([-2., -4.], [7., 4.])],
                    obstacles: vec![],
                    cores: vec![],
                })
                .collect(),
            ..WalkSite::default()
        },
    )
    .unwrap();
    let mut c = WalkController::new(WalkSettings::default()).unwrap();
    c.place(
        &world,
        &WalkTarget {
            xy: [3., 0.],
            surface: WalkSurface::Floor(key(1)),
        },
    )
    .unwrap();
    let point = |xy| RoutePoint::Level {
        position: model.lng_lat(xy).unwrap(),
        level: 2,
        height_m: 13.,
        building: Some("known".into()),
    };
    let plan = c
        .prepare_following(&world, &model, [point([3., 0.]), point([4., 0.])].to_vec())
        .unwrap()
        .unwrap();
    let pose = camera(&model, [3., 0.], 28.);
    let shot = c
        .preview_following(&plan, &world, &model, pose, VP)
        .unwrap();
    assert!((f64::from(shot.position[2]) - 14.).abs() < 1e-4);
    assert_eq!(c.current_surface(&world), Some(WalkSurface::Floor(key(1))));
    assert!(c.land_following(plan, &world, &model, pose, VP).unwrap());
    let first = c
        .input(
            &world,
            &model,
            pose,
            VP,
            CameraLimits::default(),
            &InputFrame::default(),
            0.,
        )
        .unwrap();
    assert_eq!(first.support, Some(WalkSurface::Floor(key(2))));
    assert_eq!(first.foot_m.unwrap()[2], 13.);
}

// Both a real coincident doorway and a second attempted placement during its
// physical crossing use the authored floor and cannot be confused by XY alone.
#[test]
fn coincident_door_has_a_same_side_start_and_an_active_passage_cannot_relocate() {
    use twinview::walk::{PassageKind, WalkConnection};
    let map = flat();
    let model = CameraModel::new([500_000., 0.], &map).unwrap();
    let floor = WalkSurface::Floor(FloorKey {
        building: "known".into(),
        level: 1,
    });
    let world = WalkWorld::new(
        flat(),
        WalkSite {
            walls: vec![rect([0., -5.], [10., 5.])],
            floors: vec![WalkFloor {
                key: FloorKey {
                    building: "known".into(),
                    level: 1,
                },
                height_m: 0.,
                plate: vec![rect([0., -5.], [10., 5.])],
                obstacles: vec![],
                cores: vec![],
            }],
            connectors: vec![WalkConnection {
                from: dry([0., 0.]),
                to: WalkTarget {
                    xy: [0., 0.],
                    surface: floor.clone(),
                },
                kind: PassageKind::Door,
            }],
            ..WalkSite::default()
        },
    )
    .unwrap();
    let mut c = WalkController::new(WalkSettings::default()).unwrap();
    let indoor = |xy| RoutePoint::Level {
        position: model.lng_lat(xy).unwrap(),
        level: 1,
        height_m: 0.,
        building: Some("known".into()),
    };
    let path = vec![
        RoutePoint::Ground(model.lng_lat([0., 0.]).unwrap()),
        indoor([0., 0.]),
        indoor([2., 0.]),
    ];
    let alternate = guide(&model, [[-3., 0.], [-4., 0.]]);
    let mut second_as_option = c
        .prepare_following(&world, &model, alternate.clone())
        .unwrap();
    let plan = c.prepare_following(&world, &model, path).unwrap().unwrap();
    assert_eq!(plan.start().support, WalkSurface::Outdoors);
    let chosen = model.local_xy(plan.start().position).unwrap();
    assert!(chosen[0] <= -0.23999 && plan.start().offset_m <= 0.25);
    let mut pose = camera(&model, chosen, 28.);
    assert!(c.land_following(plan, &world, &model, pose, VP).unwrap());
    let mut saw_door = false;
    for _ in 0..360 {
        let view = c
            .input(
                &world,
                &model,
                pose,
                VP,
                CameraLimits::default(),
                &InputFrame::default(),
                1. / 60.,
            )
            .unwrap();
        pose = view.pose;
        if !saw_door && view.progress == WalkProgress::Passage(PassageKind::Door) {
            saw_door = true;
            assert!(c
                .prepare_following(&world, &model, alternate.clone())
                .unwrap()
                .is_none());
            assert!(!c
                .land_following(
                    second_as_option.take().unwrap(),
                    &world,
                    &model,
                    camera(&model, [-3., 0.], 28.),
                    VP
                )
                .unwrap());
        }
        if matches!(view.progress, WalkProgress::Arrived | WalkProgress::Blocked) {
            assert!(saw_door);
            assert_eq!(view.support, Some(floor));
            assert_eq!(view.progress, WalkProgress::Arrived);
            return;
        }
    }
    panic!("the original typed passage did not finish");
}
