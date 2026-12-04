use std::{fs, path::PathBuf};
use twinview::{
    camera::{CameraLimits, CameraModel, CameraPose, CameraTransition, TransitionKind, Viewport},
    input::InputFrame,
    scene::{Manifest, Scene},
    walk::{WalkController, WalkSettings, WalkSurface, WalkTarget, WalkWorld},
};

#[test]
#[ignore = "set WALK_TWIN_DIR and WALK_SPACE_DIR to a matching terrain and walking fixture"]
fn authored_xianlin_gate_and_library_share_one_physical_camera() {
    let packed = PathBuf::from(std::env::var_os("WALK_TWIN_DIR").unwrap());
    let src = PathBuf::from(std::env::var_os("WALK_SPACE_DIR").unwrap());
    let data = |file: &str| fs::read_to_string(src.join(file)).unwrap();
    let manifest: Manifest =
        serde_json::from_slice(&fs::read(packed.join("manifest.json")).unwrap()).unwrap();
    let eager = manifest
        .eager
        .read(&mut fs::File::open(packed.join(&manifest.pack)).unwrap())
        .unwrap();
    let scene = Scene::from_manifest(manifest, &eager).unwrap();
    let model = CameraModel::from_scene(&scene).unwrap();
    let world = WalkWorld::from_artifacts(
        &scene,
        &data("entities.json"),
        &data("model.json"),
        &data("network.json"),
    )
    .unwrap();
    // Authored walkable segment projected near 南门 and the library's
    // south entrance from the pinned map's paths/entrances, not guessed.
    let gate = [118.92619343211851, 32.10846553148711];
    let library = [118.9267673, 32.1135191];
    let viewport = Viewport::pixels(960, 540);
    let limits = CameraLimits::default();
    let pose = CameraPose {
        center: gate,
        zoom: 17.,
        bearing: 0.,
        pitch: 83.,
        padding: Default::default(),
    };
    let mut ctl = WalkController::new(WalkSettings {
        air_navigation: true,
        ..WalkSettings::default()
    })
    .unwrap();
    let spawn = ctl
        .spawn_at(
            &world,
            &model,
            pose,
            viewport,
            limits,
            &WalkTarget {
                xy: model.local_xy(gate).unwrap(),
                surface: WalkSurface::Outdoors,
            },
        )
        .unwrap()
        .expect("gate stance isn't physically supported");
    let frame = ctl
        .input(
            &world,
            &model,
            spawn,
            viewport,
            limits,
            &InputFrame::default(),
            0.,
        )
        .unwrap();
    let [x, y, z] = frame.foot_m.unwrap();
    let wgs = model.lng_lat([x, y]).unwrap();
    let camera_z = f64::from(frame.camera.position[2]);
    let gate_orbit_z = model.ground_height(wgs).unwrap();
    assert!((camera_z - z - 1.6).abs() < 0.00001);
    assert!((frame.eye_over_support_m - (camera_z - z)).abs() < 0.00001);
    let forward = glam::Quat::from_array(frame.camera.quaternion) * glam::Vec3::NEG_Z;
    assert!(forward.z.abs() < 0.00001);
    assert!((wgs[0] - gate[0]).abs() < 1e-7 && (wgs[1] - gate[1]).abs() < 1e-7);

    // Retain the exact spawn and freeze its XY while raising the lens by
    // 1 cm at a time. Changing from the physical datum toward the orbit
    // datum cannot produce the old centimetre-scale jump at the boundary.
    let mut previous_z = camera_z;
    for i in 1..=32 {
        let raised = model
            .pose_at_clearance(spawn, viewport, limits, 1.6 + f64::from(i) * 0.01)
            .unwrap();
        let rising = ctl
            .input(
                &world,
                &model,
                raised,
                viewport,
                limits,
                &InputFrame::default(),
                0.,
            )
            .unwrap();
        assert_eq!(rising.foot_m, frame.foot_m);
        let delta = f64::from(rising.camera.position[2]) - previous_z;
        assert!(
            (0.009..=0.011).contains(&delta),
            "raise sample {i} jumped by {delta:.6} m"
        );
        previous_z += delta;
    }

    let overhead = model
        .pose_at_clearance(
            CameraPose {
                center: library,
                pitch: 0.,
                ..spawn
            },
            viewport,
            limits,
            500.,
        )
        .unwrap();
    let fly = CameraTransition::with_viewport(
        spawn,
        overhead,
        TransitionKind::Fly,
        Some(2400.),
        1.42,
        viewport,
    )
    .unwrap();
    let mut peak = 0.0_f64;
    for i in 0..=144 {
        let view = ctl
            .input(
                &world,
                &model,
                fly.at(i as f64 * 2400. / 144.),
                viewport,
                limits,
                &InputFrame::default(),
                1. / 60.,
            )
            .unwrap();
        let [x, y, z] = view.camera.position.map(f64::from);
        if let Some(ground) = model.lng_lat([x, y]).and_then(|xy| model.ground_height(xy)) {
            if let Some(foot) = view.foot_m.filter(|_| view.first_person_weight > 0.) {
                // At the rooted start (and while a stance still contributes
                // to the transition) clearance belongs to physical support.
                // The lens still must not be buried in the visual terrain.
                assert!(z + 1e-4 >= ground, "lens buried in terrain at frame {i}");
                assert!(z + 1e-4 >= foot[2] + 1.6, "lens below walking clearance at frame {i}");
                if view.first_person_weight >= 1. - 1e-12 {
                    assert!((z - foot[2] - 1.6).abs() < 0.00001);
                }
            } else {
                assert!(z + 1e-4 >= ground + 1.6, "lens crossed packed terrain at frame {i}");
            }
        }
        peak = peak.max(view.eye_over_support_m);
    }
    let end = ctl
        .input(
            &world,
            &model,
            overhead,
            viewport,
            limits,
            &InputFrame::default(),
            0.,
        )
        .unwrap();
    let library_z = model.ground_height(library).unwrap();
    let metres = f64::from(end.camera.position[2]) - library_z;
    assert!((metres - 500.).abs() < 0.0001);
    assert_eq!(end.pose.center, library);
    assert_eq!(end.first_person_weight, 0.);
    if let Some(dir) = std::env::var_os("CAMERA_RECEIPT_DIR").map(PathBuf::from) {
        fs::create_dir_all(&dir).unwrap();
        for (name, camera) in [("gate", frame.camera), ("library-500", end.camera)] {
            fs::write(
                dir.join(format!("{name}.camera.json")),
                serde_json::to_vec_pretty(&camera).unwrap(),
            )
            .unwrap();
        }
    }
    println!(
        "gate foot at {wgs:?}, physical z={z:.6} m, orbit datum z={gate_orbit_z:.6} m, eye clearance={:.6} m; library datum z={library_z:.6} m, overhead clearance={metres:.6} m; fly peak={peak:.6} m",
        camera_z - z
    );
    // The headless screenshot script camera can see every waypoint even
    // when physical support blocks a person. An optional acceptance check
    // follows the real frozen waypoints with normal collision and will fail
    // at the first blocker instead of treating scripted poses as walking.
    if let Some(route) = std::env::var_os("WALK_AXIS_ROUTE_JSON") {
        let route: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(route).unwrap()).unwrap();
        let waypoints: Vec<[f64; 2]> = serde_json::from_value(route["points"].clone()).unwrap();
        let mut pose = ctl
            .spawn_at(
                &world,
                &model,
                spawn,
                viewport,
                limits,
                &WalkTarget {
                    xy: model
                        .local_xy(*waypoints.first().expect("empty physical route"))
                        .unwrap(),
                    surface: WalkSurface::Outdoors,
                },
            )
            .unwrap()
            .unwrap();
        ctl.follow(
            &world,
            &model,
            waypoints
                .iter()
                .copied()
                .map(twinview::overlay::RoutePoint::Ground)
                .collect(),
        )
        .unwrap();
        let mut next = 0;
        for tick in 0..31_000 {
            let f = ctl
                .input(
                    &world,
                    &model,
                    pose,
                    viewport,
                    limits,
                    &InputFrame::default(),
                    1. / 60.,
                )
                .unwrap();
            pose = f.pose;
            if let Some(guide) = ctl.guide(&world) {
                next = guide.next_index;
            }
            match f.progress {
                twinview::walk::WalkProgress::Arrived => return,
                twinview::walk::WalkProgress::Blocked => panic!(
                    "physical route blocked after {:.3} s at {:?}; next waypoint {next} {:?}",
                    tick as f64 / 60.,
                    pose.center,
                    waypoints.get(next)
                ),
                _ => {}
            }
        }
        panic!(
            "physical route did not arrive; last pose {:?}, next waypoint {next}",
            pose.center
        );
    }
}
