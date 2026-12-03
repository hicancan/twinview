use twinview::{
    camera::{CameraLimits, CameraModel, CameraPadding, CameraPose, Viewport},
    input::{InputFrame, WalkInput},
    terrain::Terrain,
    walk::{
        WalkController, WalkPolygon, WalkSettings, WalkSite, WalkSurface, WalkTarget, WalkWorld,
    },
};
fn panel(x: [f32; 2], y: [f32; 2], z: [f32; 2]) -> [[[f32; 3]; 3]; 2] {
    let [a, b, c, d] = [
        [x[0], y[0], z[0]],
        [x[1], y[0], z[1]],
        [x[1], y[1], z[1]],
        [x[0], y[1], z[0]],
    ];
    [[a, b, c], [a, c, d]]
}
fn flat() -> Terrain {
    Terrain::from_triangles(panel([-20., 20.], [-5., 5.], [0., 0.]))
}
fn target(x: f64, y: f64) -> WalkTarget {
    WalkTarget {
        xy: [x, y],
        surface: WalkSurface::Outdoors,
    }
}
fn approach(world: &WalkWorld, start: f64, sign: f64, hz: u32, time: f64) -> [f64; 3] {
    let base = flat();
    let model = CameraModel::new([500_000., 0.], &base).unwrap();
    let mut ctr = WalkController::new(WalkSettings::default()).unwrap();
    ctr.place(world, &target(start, 0.)).unwrap();
    let mut pose = CameraPose {
        center: model.lng_lat([start, 0.]).unwrap(),
        zoom: 28.,
        bearing: 0.,
        pitch: 85.,
        padding: CameraPadding::default(),
    };
    let intent = InputFrame {
        walk: WalkInput {
            move_axis: [sign, 0.],
            ..WalkInput::default()
        },
        ..InputFrame::default()
    };
    let mut foot = [start, 0., 0.];
    for _ in 0..(f64::from(hz) * time) as u32 {
        let next = ctr
            .input(
                world,
                &model,
                pose,
                Viewport::pixels(950, 670),
                CameraLimits::default(),
                &intent,
                1. / f64::from(hz),
            )
            .unwrap();
        pose = next.pose;
        foot = next.foot_m.unwrap();
    }
    foot
}
fn curb(height: f32, width: f32, backed: bool) -> WalkWorld {
    WalkWorld::new(
        Terrain::from_triangles(
            panel([-10., if backed { 10. } else { 0. }], [-5., 5.], [0., 0.])
                .into_iter()
                .chain(panel([0., width], [-5., 5.], [height, height])),
        ),
        WalkSite::default(),
    )
    .unwrap()
}
#[test]
fn bounded_curb_is_walkable_in_both_directions_at_different_frame_rates() {
    assert_eq!(WalkSettings::default().maximum_step_m, 0.180);
    assert!(WalkController::new(WalkSettings {
        maximum_step_m: 0.181,
        ..WalkSettings::default()
    })
    .is_err());
    for run_hz in [30, 60, 120] {
        for (rise, backed) in [(0.079, false), (0.084, true), (0.18, false)] {
            let world = curb(rise, 10., backed);
            let up = approach(&world, -1., 1., run_hz, 2.);
            let down = approach(&world, 1., -1., run_hz, 2.);
            assert!(
                up[0] > 1.5 && (up[2] - f64::from(rise)).abs() < 1e-6,
                "{run_hz} {rise} {backed} {up:?}"
            );
            assert!(
                down[0] < -1.5 && down[2].abs() < 1e-6,
                "{run_hz} {rise} {backed} {down:?}"
            );
        }
    }
}
#[test]
fn over_limit_rise_and_drop_cannot_be_taken_as_a_step() {
    for rise in [0.181, 0.33, 0.70] {
        let world = curb(rise, 10., false);
        let up = approach(&world, -1., 1., 60, 3.);
        let down = approach(&world, 1., -1., 60, 3.);
        assert!(up[0] <= 0.00002 && up[2].abs() < 1e-5, "{rise} {up:?}");
        assert!(
            down[0] >= -0.00002 && (down[2] - f64::from(rise)).abs() < 1e-5,
            "{rise} {down:?}"
        );
    }
}
#[test]
fn steep_continuous_plane_never_accumulates_step_allowance() {
    let t = Terrain::from_triangles(
        panel([-10., 0.], [-5., 5.], [0., 0.])
            .into_iter()
            .chain(panel([0., 2.], [-5., 5.], [0., 2.4]))
            .chain(panel([2., 10.], [-5., 5.], [2.4, 2.4])),
    );
    let world = WalkWorld::new(
        t,
        WalkSite {
            steps: vec![[[-1., 0.], [3., 0.]]],
            ..WalkSite::default()
        },
    )
    .unwrap();
    for hz in [30, 120] {
        let up = approach(&world, -1., 1., hz, 20.);
        let down = approach(&world, 3., -1., hz, 20.);
        assert!(up[0] <= 0.00002 && up[2].abs() < 1e-5, "{hz} {up:?}");
        assert!(
            down[0] >= 2. - 0.00002 && (down[2] - 2.4).abs() < 1e-5,
            "{hz} {down:?}"
        );
    }
}
#[test]
fn projection_gap_and_off_axis_hole_in_the_landing_cannot_be_stepped() {
    let left = panel([-10., 0.], [-5., 5.], [0., 0.]);
    let slit = Terrain::from_triangles(left.into_iter().chain(panel(
        [0.002, 10.],
        [-5., 5.],
        [0.079, 0.079],
    )));
    let world = WalkWorld::new(slit, WalkSite::default()).unwrap();
    let end = approach(&world, -1., 1., 60, 3.);
    assert!(end[0] <= 0.00002, "{end:?}");
    let holes = Terrain::from_triangles(
        left.into_iter()
            .chain(panel([0., 0.12], [-5., 5.], [0.079, 0.079]))
            .chain(panel([0.14, 10.], [-5., 5.], [0.079, 0.079]))
            .chain(panel([0.12, 0.14], [-5., 0.070], [0.079, 0.079]))
            .chain(panel([0.12, 0.14], [0.072, 5.], [0.079, 0.079])),
    );
    let world = WalkWorld::new(holes, WalkSite::default()).unwrap();
    // The 20x2 mm void is not on the centreline or a conventional four-cardinal
    // body probe; the local support strip still sees it.
    let end = approach(&world, -1., 1., 60, 3.);
    assert!(end[0] <= 0.00002, "{end:?}");
}
#[test]
fn a_thin_protrusion_is_not_a_landing_and_a_wall_remains_solid() {
    let stripe = curb(0.079, 0.04, true);
    let end = approach(&stripe, -1., 1., 60, 3.);
    assert!(end[0] <= 0.00002, "{end:?}");
    let ground = Terrain::from_triangles(
        panel([-10., 0.], [-5., 5.], [0., 0.])
            .into_iter()
            .chain(panel([0., 10.], [-5., 5.], [0.08, 0.08])),
    );
    let wall = WalkPolygon(vec![vec![[0.12, -1.], [0.15, -1.], [0.15, 1.], [0.12, 1.]]]);
    let world = WalkWorld::new(
        ground,
        WalkSite {
            walls: vec![wall],
            ..WalkSite::default()
        },
    )
    .unwrap();
    let end = approach(&world, -1., 1., 60, 3.);
    assert!(
        end[0] < -0.12 && end[0] > -0.124 && end[2].abs() < 0.00002,
        "{end:?}"
    );
}

#[test]
fn traversing_a_cross_slope_keeps_the_directional_grade() {
    // Forward x rise is zero. The norm of the full plane gradient is 1.2,
    // but we never climb its steep y direction.
    let t = Terrain::from_triangles([
        [[-10., -5., -6.], [10., -5., -6.], [10., 5., 6.]],
        [[-10., -5., -6.], [10., 5., 6.], [-10., 5., 6.]],
    ]);
    let w = WalkWorld::new(t, WalkSite::default()).unwrap();
    let p = approach(&w, -1., 1., 60, 2.);
    assert!(p[0] > 1.5 && p[2].abs() < 0.000001, "{p:?}");
}

#[test]
fn real_treads_are_not_a_steep_plane_split_into_substeps() {
    let terrains = panel([-10., 0.], [-5., 5.], [0., 0.])
        .into_iter()
        .chain(panel([0., 0.30], [-5., 5.], [0.13, 0.13]))
        .chain(panel([0.30, 0.60], [-5., 5.], [0.26, 0.26]))
        .chain(panel([0.60, 10.], [-5., 5.], [0.39, 0.39]));
    let w = WalkWorld::new(Terrain::from_triangles(terrains), WalkSite::default()).unwrap();
    let up = approach(&w, -1., 1., 60, 2.);
    let down = approach(&w, 1., -1., 60, 2.);
    assert!(up[0] > 1.5 && (up[2] - 0.39).abs() < 0.000001, "{up:?}");
    assert!(down[0] < -1.5 && down[2].abs() < 0.000001, "{down:?}");
}
