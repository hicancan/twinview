use twinview::{
    camera::{CameraLimits, CameraModel, CameraPadding, CameraPose, Viewport},
    input::{InputFrame, MapAction, WalkInput},
    overlay::RoutePoint,
    terrain::Terrain,
    walk::{
        FloorKey, PassageKind, WalkConnection, WalkController, WalkCore, WalkFloor, WalkFrame,
        WalkPolygon, WalkProgress, WalkSettings, WalkSite, WalkSurface, WalkTarget, WalkWorld,
    },
};

fn rect(a: [f64; 2], b: [f64; 2]) -> WalkPolygon {
    WalkPolygon(vec![vec![a, [b[0], a[1]], b, [a[0], b[1]]]])
}
fn slab(x: [f32; 2], y: [f32; 2], z: [f32; 2]) -> [[[f32; 3]; 3]; 2] {
    let a = [x[0], y[0], z[0]];
    let b = [x[1], y[0], z[1]];
    let c = [x[1], y[1], z[1]];
    let d = [x[0], y[1], z[0]];
    [[a, b, c], [a, c, d]]
}
fn flat() -> Terrain {
    Terrain::from_triangles(slab([-36., 36.], [-36., 36.], [0., 0.]))
}
fn dry(xy: [f64; 2]) -> WalkTarget {
    WalkTarget {
        xy,
        surface: WalkSurface::Outdoors,
    }
}
fn room(xy: [f64; 2], level: i32) -> WalkTarget {
    WalkTarget {
        xy,
        surface: WalkSurface::Floor(FloorKey {
            building: "example".into(),
            level,
        }),
    }
}

struct Harness<'a> {
    walk: WalkController,
    model: CameraModel<'a>,
    pose: CameraPose,
}
impl<'a> Harness<'a> {
    fn new(map: &'a Terrain, world: &WalkWorld, at: WalkTarget) -> Self {
        let model = CameraModel::new([500_000., 0.], map).unwrap();
        let mut walk = WalkController::new(WalkSettings::default()).unwrap();
        walk.place(world, &at).unwrap();
        let pose = CameraPose {
            center: model.lng_lat(at.xy).unwrap(),
            zoom: 28.,
            bearing: 0.,
            pitch: 20.,
            padding: CameraPadding::default(),
        };
        Self { walk, model, pose }
    }
    fn frame(&mut self, world: &WalkWorld, input: WalkInput, dt: f64) -> WalkFrame {
        let view = self
            .walk
            .input(
                world,
                &self.model,
                self.pose,
                Viewport::pixels(960, 540),
                CameraLimits::default(),
                &InputFrame {
                    walk: input,
                    ..InputFrame::default()
                },
                dt,
            )
            .unwrap();
        self.pose = view.pose;
        view
    }
    fn route(
        &mut self,
        world: &WalkWorld,
        stops: impl IntoIterator<Item = WalkTarget>,
    ) -> anyhow::Result<()> {
        let points = stops
            .into_iter()
            .map(|p| {
                let position = self.model.lng_lat(p.xy).unwrap();
                match p.surface {
                    WalkSurface::Outdoors => RoutePoint::Ground(position),
                    WalkSurface::Floor(f) => RoutePoint::Level {
                        position,
                        level: f.level,
                        height_m: (f.level - 1) as f32 * 3.6,
                        building: Some(f.building),
                    },
                }
            })
            .collect();
        self.walk.follow(world, &self.model, points)
    }
}

#[test]
fn one_height_axis_round_trips_and_at_eye_level_is_horizontal_without_bob() {
    let terrain = flat();
    let world = WalkWorld::new(flat(), WalkSite::default()).unwrap();
    let mut h = Harness::new(&terrain, &world, dry([0., 0.]));
    let mut last_height = f64::INFINITY;
    let mut last_weight = 0.;
    let mut tested_blend = false;
    for index in 0..96 {
        h.pose.zoom = 16. + index as f64 * 0.125;
        let f = h.frame(&world, WalkInput::default(), 1. / 60.);
        assert!(f.eye_over_support_m <= last_height + 0.0001);
        assert!(f.first_person_weight >= last_weight - 1e-6);
        tested_blend |= (0.01..0.99).contains(&f.first_person_weight);
        if f.first_person_weight == 0. {
            let orbit = h
                .model
                .scene_camera(&h.pose, Viewport::pixels(960, 540))
                .unwrap();
            assert_eq!(orbit.position, f.camera.position);
            assert_eq!(orbit.quaternion, f.camera.quaternion);
            assert_eq!(orbit.fov_v_deg, f.camera.fov_v_deg);
        }
        last_height = f.eye_over_support_m;
        last_weight = f.first_person_weight;
    }
    assert!(tested_blend);
    assert!((last_height - 1.6).abs() < 1e-6 && (last_weight - 1.).abs() < 1e-6);
    let f = h.frame(&world, WalkInput::default(), 1. / 60.);
    assert!((f.camera.fov_v_deg - 75.).abs() < 1e-5);
    assert!(f.camera.near_m() < 0.16);
    let forward = glam::Quat::from_array(f.camera.quaternion) * glam::Vec3::NEG_Z;
    assert!(forward.z.abs() < 1e-6);
    let walk = WalkInput {
        move_axis: [0., 1.],
        boost: true,
        ..WalkInput::default()
    };
    let mut peak = 0_f32;
    for _ in 0..96 {
        let f = h.frame(&world, walk, 1. / 60.);
        assert!((f.camera.position[2] - 1.6).abs() < 1e-5);
        peak = peak.max(f.vignette);
    }
    assert!((0.07..=0.10).contains(&peak));
    let mut next_pose = h.pose;
    for _ in 0..40 {
        let f = h
            .walk
            .input(
                &world,
                &h.model,
                next_pose,
                Viewport::pixels(960, 540),
                CameraLimits::default(),
                &InputFrame {
                    map: vec![MapAction::Transform {
                        before: None,
                        after: None,
                        zoom_delta: -0.16,
                        bearing_delta: 0.,
                        pitch_delta: 0.,
                    }],
                    ..InputFrame::default()
                },
                1. / 60.,
            )
            .unwrap();
        next_pose = f.pose;
        if next_pose.zoom < 22. {
            assert_eq!(f.first_person_weight, 0.);
        }
    }
    assert!(next_pose.zoom < 22.);
}

#[test]
fn swept_body_slides_diagonal_walls_and_refuses_water_or_an_unloaded_deck() {
    let terrain = flat();
    let world = WalkWorld::new(
        flat(),
        WalkSite {
            walls: vec![rect([1.5, -20.], [2.1, 12.])],
            ..WalkSite::default()
        },
    )
    .unwrap();
    let mut h = Harness::new(&terrain, &world, dry([0., -3.]));
    let go = WalkInput {
        move_axis: [0.7, 0.7],
        boost: true,
        ..WalkInput::default()
    };
    let mut at = [0.; 3];
    for _ in 0..96 {
        at = h.frame(&world, go, 1. / 60.).foot_m.unwrap();
    }
    assert!(at[0] <= 1.26 && at[0] > 1.23 && at[1] > -0.3, "{at:?}");
    assert!(!h.walk.walk_to(&world, &h.model, &dry([3., at[1]])).unwrap());

    let gap = Terrain::from_triangles(
        slab([-10., 4.], [-8., 8.], [0., 0.])
            .into_iter()
            .chain(slab([6., 15.], [-8., 8.], [0., 0.])),
    );
    let water = WalkWorld::new(gap, WalkSite::default()).unwrap();
    let mut h = Harness::new(&terrain, &water, dry([0., 0.]));
    let move_east = WalkInput {
        move_axis: [1., 0.],
        boost: true,
        ..WalkInput::default()
    };
    for _ in 0..170 {
        at = h.frame(&water, move_east, 1. / 60.).foot_m.unwrap();
    }
    assert!((3.70..3.85).contains(&at[0]), "{at:?}");
    assert!(!h.walk.walk_to(&water, &h.model, &dry([7., 0.])).unwrap());
    assert!(h.walk.place(&water, &dry([5., 0.])).is_err());
}

#[test]
fn represented_ramp_and_geometry_verified_step_use_the_same_world_surface() {
    let terrain = flat();
    let slope_terrain = || {
        Terrain::from_triangles(
            slab([-12., 0.], [-6., 6.], [0., 0.])
                .into_iter()
                .chain(slab([0., 4.], [-6., 6.], [0., 1.]))
                .chain(slab([4., 10.], [-6., 6.], [1.18, 1.18])),
        )
    };
    let area = WalkWorld::new(
        slope_terrain(),
        WalkSite {
            steps: vec![[[3.4, 0.], [4.6, 0.]]],
            ..WalkSite::default()
        },
    )
    .unwrap();
    let mut h = Harness::new(&terrain, &area, dry([-2., 0.]));
    let go = WalkInput {
        move_axis: [1., 0.],
        boost: true,
        ..WalkInput::default()
    };
    let mut end = [0.; 3];
    for _ in 0..180 {
        end = h.frame(&area, go, 1. / 60.).foot_m.unwrap();
    }
    assert!(end[0] > 5.0 && (end[2] - 1.18).abs() < 0.0001, "{end:?}");
    let unregistered = WalkWorld::new(slope_terrain(), WalkSite::default()).unwrap();
    let mut h = Harness::new(&terrain, &unregistered, dry([-2., 0.]));
    for _ in 0..180 {
        end = h.frame(&unregistered, go, 1. / 60.).foot_m.unwrap();
    }
    // A geometric curb does not depend on a marker or a path segment label.
    assert!(end[0] > 5.0 && (end[2] - 1.18).abs() < 0.0001, "{end:?}");
}

fn storeys(kind: PassageKind) -> WalkWorld {
    let floor = |level: i32| WalkFloor {
        key: FloorKey {
            building: "example".into(),
            level,
        },
        height_m: (level - 1) as f64 * 3.6,
        plate: vec![WalkPolygon(vec![
            vec![[0., 0.], [10., 0.], [10., 10.], [0., 10.]],
            vec![[3., 6.], [7., 6.], [7., 9.], [3., 9.]],
        ])],
        obstacles: vec![rect([9., 0.], [10., 4.])],
        cores: vec![WalkCore {
            kind,
            shapes: vec![rect([6., 2.], [8., 4.])],
        }],
    };
    WalkWorld::new(
        flat(),
        WalkSite {
            walls: vec![rect([0., 0.], [10., 10.])],
            floors: vec![floor(1), floor(2)],
            connectors: vec![
                WalkConnection {
                    from: dry([0., 3.]),
                    to: room([0., 3.], 1),
                    kind: PassageKind::Door,
                },
                WalkConnection {
                    from: room([6., 3.], 1),
                    to: room([8., 3.], 2),
                    kind,
                },
                WalkConnection {
                    from: room([2., 4.], 1),
                    to: room([2., 4.], 2),
                    kind: PassageKind::Path,
                },
            ],
            ..WalkSite::default()
        },
    )
    .unwrap()
}

#[test]
fn typed_route_enters_the_real_threshold_climbs_the_stair_and_stops_at_room_wall() {
    let terrain = flat();
    let world = storeys(PassageKind::Stairs);
    assert_eq!(world.usable_connections(), 2);
    assert_eq!(world.withheld_connections(), 1);
    let mut h = Harness::new(&terrain, &world, dry([-1.5, 3.]));
    assert!(h
        .route(&world, [dry([-1.5, 3.]), room([2., 4.], 2)])
        .is_err());
    h.route(
        &world,
        [
            dry([-1.5, 3.]),
            dry([0., 3.]),
            room([0., 3.], 1),
            room([5.63, 3.], 1),
            room([6., 3.], 1),
            room([8., 3.], 2),
            room([9., 3.], 2),
        ],
    )
    .unwrap();
    let mut at = WalkProgress::Idle;
    let mut saw_door = false;
    let mut saw_stair = false;
    let mut end = [0.; 3];
    let mut last_layer = None;
    for _ in 0..1200 {
        let frame = h.frame(&world, WalkInput::default(), 1. / 60.);
        at = frame.progress;
        end = frame.foot_m.unwrap();
        last_layer = frame.support;
        saw_door |= at == WalkProgress::Passage(PassageKind::Door);
        saw_stair |= at == WalkProgress::Passage(PassageKind::Stairs);
        if matches!(at, WalkProgress::Arrived | WalkProgress::Blocked) {
            break;
        }
    }
    assert_eq!(last_layer, Some(room([0., 0.], 2).surface));
    assert!(
        saw_door && saw_stair && at == WalkProgress::Arrived,
        "{at:?}, {end:?}"
    );
    assert!(
        (8.67..=8.77).contains(&end[0]) && (end[2] - 3.6).abs() < 0.001,
        "{end:?}"
    );
    assert!(!h
        .walk
        .walk_to(&world, &h.model, &room([5., 7.], 2))
        .unwrap());
}

#[test]
fn floor_request_uses_reachable_lift_once_and_does_not_leave_a_corridor_at_random() {
    let terrain = flat();
    let world = storeys(PassageKind::Lift);
    let request = WalkInput {
        floor_step: 1,
        ..WalkInput::default()
    };
    let mut h = Harness::new(&terrain, &world, room([2., 3.], 1));
    let away = h.frame(&world, request, 1. / 60.);
    assert_eq!(away.support, Some(room([0., 0.], 1).surface));
    assert_ne!(away.progress, WalkProgress::Passage(PassageKind::Lift));
    h = Harness::new(&terrain, &world, room([5.72, 3.], 1));
    let launch = h.frame(&world, request, 1. / 60.);
    assert_eq!(launch.progress, WalkProgress::Passage(PassageKind::Lift));
    let mut center = Vec::new();
    let mut arrived = false;
    for _ in 0..420 {
        let frame = h.frame(&world, WalkInput::default(), 1. / 60.);
        let foot = frame.foot_m.unwrap();
        if (0.1..3.5).contains(&foot[2]) {
            center.push(foot);
        }
        if frame.support == Some(room([0., 0.], 2).surface) {
            arrived = true;
            break;
        }
    }
    assert!(
        center.len() > 80
            && center
                .iter()
                .all(|p| (p[0] - 7.).abs() < 1e-6 && (p[1] - 3.).abs() < 1e-6)
    );
    assert!(arrived);
}

#[test]
#[ignore = "set WALK_TWIN_DIR and WALK_SPACE_DIR to one published campus generation"]
fn compiled_artifacts_keep_outdoor_water_and_unsupported_interior_out_of_walkable_space() {
    use std::{fs, path::PathBuf};
    use twinview::scene::{Manifest, Scene};
    let data = PathBuf::from(std::env::var_os("WALK_TWIN_DIR").unwrap());
    let space = PathBuf::from(std::env::var_os("WALK_SPACE_DIR").unwrap());
    let m: Manifest =
        serde_json::from_slice(&fs::read(data.join("manifest.json")).unwrap()).unwrap();
    let mut pack = fs::File::open(data.join(&m.pack)).unwrap();
    let eager = m.eager.read(&mut pack).unwrap();
    let scene = Scene::from_manifest(m, &eager).unwrap();
    let world = WalkWorld::from_artifacts(
        &scene,
        &fs::read_to_string(space.join("entities.json")).unwrap(),
        &fs::read_to_string(space.join("model.json")).unwrap(),
        &fs::read_to_string(space.join("network.json")).unwrap(),
    )
    .unwrap();
    assert!(world.floor_count() > 1 && world.usable_connections() > 1);
    println!(
        "{} modeled floors, {} usable passages, {} conservatively held",
        world.floor_count(),
        world.usable_connections(),
        world.withheld_connections()
    );
    let model = CameraModel::from_scene(&scene).unwrap();
    let lake = scene.reflection_plane().unwrap();
    let mut checked = false;
    let mut walk = WalkController::new(WalkSettings::default()).unwrap();
    for i in 1..16 {
        for j in 1..16 {
            let x = lake.min.x + (lake.max.x - lake.min.x) * i as f32 / 16.;
            let y = lake.min.y + (lake.max.y - lake.min.y) * j as f32 / 16.;
            let xy = [f64::from(x), f64::from(y)];
            if scene
                .terrain()
                .height(xy)
                .is_some_and(|z| (z - f64::from(lake.level)).abs() < 0.001)
            {
                assert!(walk.place(&world, &dry(xy)).is_err());
                checked = true;
            }
        }
    }
    assert!(checked);

    let Some(replay) = std::env::var_os("WALK_ROUTE_JSONL") else {
        return;
    };
    for line in fs::read_to_string(replay).unwrap().lines() {
        let entry: serde_json::Value = serde_json::from_str(line).unwrap();
        let route: Vec<RoutePoint> =
            serde_json::from_value(entry["response"]["routes"][0]["path"].clone()).unwrap();
        let waypoint = |p: &RoutePoint| {
            let (ll, surface) = match p {
                RoutePoint::Ground(ll)
                | RoutePoint::Level {
                    position: ll,
                    level: 0,
                    ..
                } => (*ll, WalkSurface::Outdoors),
                RoutePoint::Level {
                    position,
                    level,
                    building,
                    ..
                } => (
                    *position,
                    WalkSurface::Floor(FloorKey {
                        building: building.clone().unwrap(),
                        level: *level,
                    }),
                ),
            };
            WalkTarget {
                xy: model.local_xy(ll).unwrap(),
                surface,
            }
        };
        let first = waypoint(&route[0]);
        let next = route
            .iter()
            .skip(1)
            .map(waypoint)
            .find(|p| {
                p.surface == first.surface
                    && glam::DVec2::from_array(p.xy).distance(glam::DVec2::from_array(first.xy))
                        > 0.30
            })
            .unwrap();
        let a = glam::DVec2::from_array(first.xy);
        let heading = (glam::DVec2::from_array(next.xy) - a).normalize_or_zero();
        let start = (0..24).find_map(|i| {
            let rotation = f64::from((i + 1) / 2) * std::f64::consts::TAU / 24.
                * if i % 2 == 0 { -1. } else { 1. };
            let dir = glam::DVec2::from_angle(rotation).rotate(heading);
            [0., 0.26, 0.30, 0.34].into_iter().find_map(|d| {
                let at = WalkTarget {
                    xy: (a + dir * d).to_array(),
                    surface: first.surface.clone(),
                };
                walk.place(&world, &at).ok().map(|_| at)
            })
        });
        let Some(start) = start else {
            println!(
                "{} → {}: first interval has no capsule clearance",
                entry["origin"], entry["destination"]
            );
            continue;
        };
        if let Err(error) = walk.follow(&world, &model, route) {
            println!("{} → {}: {}", entry["origin"], entry["destination"], error);
            continue;
        }
        let mut pose = CameraPose {
            center: model.lng_lat(start.xy).unwrap(),
            zoom: 28.,
            bearing: 0.,
            pitch: 20.,
            padding: CameraPadding::default(),
        };
        let mut status = WalkProgress::Idle;
        let mut parts = std::collections::BTreeSet::new();
        for _ in 0..60 * 420 {
            let frame = walk
                .input(
                    &world,
                    &model,
                    pose,
                    Viewport::pixels(960, 540),
                    CameraLimits::default(),
                    &InputFrame::default(),
                    1. / 60.,
                )
                .unwrap();
            pose = frame.pose;
            status = frame.progress;
            if let WalkProgress::Passage(kind) = status {
                parts.insert(format!("{kind:?}"));
            }
            if matches!(status, WalkProgress::Blocked | WalkProgress::Arrived) {
                break;
            }
        }
        println!(
            "{} → {}: {status:?} {parts:?}",
            entry["origin"], entry["destination"]
        );
        assert!(matches!(
            status,
            WalkProgress::Blocked | WalkProgress::Arrived
        ));
    }
}

#[test]
fn no_device_shader_validation_for_walking_comfort_and_route_cap() {
    for shader in [
        concat!(
            include_str!("../core/src/frame.wgsl"),
            include_str!("../core/src/night.wgsl"),
            include_str!("../core/src/atmosphere.wgsl"),
            include_str!("../core/src/post.wgsl")
        ),
        include_str!("../core/src/overlay.wgsl"),
    ] {
        let module = wgpu::naga::front::wgsl::parse_str(shader)
            .unwrap_or_else(|error| panic!("{}", error.emit_to_string(shader)));
        wgpu::naga::valid::Validator::new(
            wgpu::naga::valid::ValidationFlags::all(),
            wgpu::naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }
}

#[test]
fn unsupported_map_focus_cannot_lower_the_walking_camera_into_water() {
    let map = flat();
    let dry_map = Terrain::from_triangles(slab([-12., -4.], [-12., 12.], [0., 0.]));
    let world = WalkWorld::new(dry_map, WalkSite::default()).unwrap();
    let model = CameraModel::new([500_000., 0.], &map).unwrap();
    let mut walk = WalkController::new(WalkSettings::default()).unwrap();
    let pose = CameraPose {
        center: [117., 0.],
        zoom: 28.,
        bearing: 0.,
        pitch: 20.,
        padding: CameraPadding::default(),
    };
    let output = walk
        .input(
            &world,
            &model,
            pose,
            Viewport::pixels(960, 540),
            CameraLimits::default(),
            &InputFrame {
                walk: WalkInput {
                    move_axis: [1., 0.],
                    boost: true,
                    ..WalkInput::default()
                },
                ..InputFrame::default()
            },
            1. / 60.,
        )
        .unwrap();
    assert!(output.foot_m.is_none() && output.first_person_weight == 0.);
    assert!(output.camera.position[2] >= 13.99);
}
