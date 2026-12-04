//! Deterministic aerial inspection of whole terrain features, separate from
//! the prescribed 500 m route keyframe.
use super::native::{save, tex, visible};
use anyhow::{ensure, Context, Result};
use glam::{DVec2, Mat3, Quat, Vec3};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    path::Path,
};
use twinview::{
    gpu::{Grade, Renderer},
    scene::{Camera, Scene},
};

#[derive(Deserialize)]
struct Footprint {
    name: String,
    bounds_m: [f64; 4],
    source_peak_xy_m: [f64; 2],
    source_peak_orthometric_m: f64,
}
#[derive(Deserialize)]
struct Input {
    format: String,
    origin_easting_northing: [f64; 2],
    footprints: Vec<Footprint>,
    campus_bounds_m: [f64; 4],
    source: Value,
}
struct Feature {
    name: String,
    points: Vec<Vec3>,
    bounds: [f64; 4],
    reference: Vec3,
    crest: Vec3,
    min: f32,
    expected_peak_m: f64,
}
pub struct Overview {
    pub pose: Camera,
    report: Value,
}
#[derive(Clone, Copy)]
struct Projection {
    uv: [f32; 2],
    depth: f32,
}
fn project(pose: &Camera, point: Vec3) -> Option<Projection> {
    let [x, y, z, w] = (pose.vp() * point.extend(1.)).to_array();
    if w <= 0. || ![x, y, z, w].iter().all(|v| v.is_finite()) {
        return None;
    }
    let p = Projection {
        uv: [0.5 + 0.5 * x / w, 0.5 - 0.5 * y / w],
        depth: z / w,
    };
    (0. ..=1.).contains(&p.depth).then_some(p)
}
fn inside(p: Projection) -> bool {
    p.uv.into_iter().all(|v| (0.045..=0.955).contains(&v))
}
fn sample(scene: &Scene, xy: [f64; 2]) -> Result<Vec3> {
    let z = scene
        .terrain()
        .height(xy)
        .with_context(|| format!("no packed terrain at {xy:?}"))?;
    ensure!(z.is_finite(), "non-finite packed terrain at {xy:?}");
    Ok(Vec3::new(xy[0] as f32, xy[1] as f32, z as f32))
}
fn sample_bounds(scene: &Scene, bounds: [f64; 4]) -> Result<Vec<Vec3>> {
    let [west, south, east, north] = bounds;
    ensure!(
        bounds.iter().all(|v| v.is_finite())
            && east > west
            && north > south
            && east - west <= 4500.
            && north - south <= 4500.,
        "invalid terrain extent"
    );
    let cols = ((east - west) / 32.).ceil() as usize;
    let rows = ((north - south) / 32.).ceil() as usize;
    (0..=cols)
        .flat_map(|x| {
            (0..=rows).map(move |y| {
                (
                    west + (east - west) * x as f64 / cols as f64,
                    south + (north - south) * y as f64 / rows as f64,
                )
            })
        })
        .map(|(x, y)| sample(scene, [x, y]))
        .collect()
}
fn view(eye: Vec3, target: Vec3, fov: f32, width: u32, height: u32) -> Camera {
    let forward = (target - eye).normalize();
    let right = forward.cross(Vec3::Z).normalize();
    let up = right.cross(forward).normalize();
    let quaternion = Quat::from_mat3(&Mat3::from_cols(right, up, -forward)).normalize();
    Camera {
        position: eye.to_array(),
        quaternion: quaternion.to_array(),
        fov_v_deg: fov,
        width,
        height,
        center_offset: [0.; 2],
    }
}
fn terrain_clearance(scene: &Scene, eye: Vec3, point: Vec3) -> Option<f32> {
    let d = point - eye;
    let meters = d.truncate().length();
    let mut min = f32::INFINITY;
    // No comparison at the hit itself: this is a visibility ray TO the crest.
    // Inspect the terrain along the ray at <= 8 m horizontal spacing and stop
    // 16 m short of the hit to avoid classifying the last terrain cell as a blocker.
    let n = ((meters - 16.) / 8.).floor().max(0.) as usize;
    if n == 0 {
        return None;
    }
    for i in 1..=n {
        let p = eye + d * (8. * i as f32 / meters);
        let ground = scene.terrain().height([p.x as f64, p.y as f64])?;
        min = min.min(p.z - ground as f32);
    }
    min.is_finite().then_some(min)
}
impl Overview {
    pub fn read(
        path: &Path,
        scene: &Scene,
        manifest_json: &str,
        width: u32,
        height: u32,
        locked_pose: Option<&Path>,
    ) -> Result<Self> {
        let cfg: Input = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(
            cfg.format == "twinview-regional-overview/1" && (2..=8).contains(&cfg.footprints.len()),
            "invalid regional overview fixture"
        );
        let expected = scene
            .manifest
            .origin_easting_northing
            .context("scene has no local metre origin")?;
        ensure!(
            DVec2::from_array(expected).distance(DVec2::from_array(cfg.origin_easting_northing))
                <= 0.05,
            "overview fixture and terrain use different metre origins"
        );
        let manifest: Value = serde_json::from_str(manifest_json)?;
        let datum = manifest
            .get("vertical_datum")
            .context("missing packed vertical datum")?;
        ensure!(
            datum["crs"].as_str() == Some("EPSG:3855"),
            "source peak heights use EGM2008 datum (EPSG:3855)"
        );
        let vertical = datum["origin_m"]
            .as_f64()
            .context("datum is missing absolute origin height")?;
        let features = cfg
            .footprints
            .iter()
            .map(|f| {
                let [a, b, c, d] = f.bounds_m;
                let [x, y] = f.source_peak_xy_m;
                ensure!(
                    (a..=c).contains(&x)
                        && (b..=d).contains(&y)
                        && f.source_peak_orthometric_m.is_finite(),
                    "invalid reference crest for {}",
                    f.name
                );
                let points = sample_bounds(scene, f.bounds_m)
                    .with_context(|| format!("inspect {}", f.name))?;
                let reference = sample(scene, f.source_peak_xy_m)?;
                let min = points.iter().map(|p| p.z).fold(f32::INFINITY, f32::min);
                let crest = *points.iter().max_by(|p, q| p.z.total_cmp(&q.z)).unwrap();
                Ok(Feature {
                    name: f.name.clone(),
                    points,
                    bounds: f.bounds_m,
                    reference,
                    crest,
                    min,
                    expected_peak_m: f.source_peak_orthometric_m,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let campus = sample_bounds(scene, cfg.campus_bounds_m)?;
        let all: Vec<Vec3> = features
            .iter()
            .flat_map(|m| m.points.iter().copied())
            .chain(campus.iter().copied())
            .collect();
        let (lo, hi) = all.iter().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(lo, hi), p| (lo.min(*p), hi.max(*p)),
        );
        let center = (lo + hi) * 0.5;
        let mut best: Option<(f32, Camera)> = None;
        if let Some(path) = locked_pose {
            let pose: Camera = serde_json::from_slice(&fs::read(path)?)?;
            pose.check()?;
            ensure!(
                pose.width == width && pose.height == height,
                "locked panorama viewport mismatch"
            );
            let eye = Vec3::from_array(pose.position);
            ensure!(
                eye.z - sample(scene, [eye.x as f64, eye.y as f64])?.z > 500.,
                "regional panorama must be a separate view above 500 m AGL"
            );
            ensure!(
                all.iter().all(|p| project(&pose, *p).is_some_and(inside)),
                "locked panorama no longer contains the bounds"
            );
            ensure!(
                features.iter().all(|f| [f.crest, f.reference]
                    .into_iter()
                    .all(|p| terrain_clearance(scene, eye, p).is_some_and(|z| z >= 0.75))),
                "locked panorama no longer has clear crest rays"
            );
            best = Some((f32::NEG_INFINITY, pose));
        }
        if locked_pose.is_none() {
            for agl in [700., 850., 1000., 1200., 1450., 1750., 2050.] {
                for stand in [0.65, 0.90, 1.16, 1.48] {
                    for xoffset in [0., -0.13, 0.13] {
                        let xy = [
                            (center.x + agl * xoffset) as f64,
                            (center.y - agl * stand) as f64,
                        ];
                        let Some(ground) = scene.terrain().height(xy) else {
                            continue;
                        };
                        let eye = Vec3::new(xy[0] as f32, xy[1] as f32, ground as f32 + agl);
                        for fov in [54., 60., 66., 72., 78., 86.] {
                            let pose = view(eye, center, fov, width, height);
                            if !all.iter().all(|p| project(&pose, *p).is_some_and(inside)) {
                                continue;
                            }
                            if !features.iter().all(|f| {
                                [f.crest, f.reference].into_iter().all(|p| {
                                    terrain_clearance(scene, eye, p).is_some_and(|z| z >= 0.75)
                                })
                            }) {
                                continue;
                            }
                            let angle = (eye.z - center.z)
                                .atan2((eye - center).truncate().length())
                                .to_degrees();
                            let score = agl * 0.007
                                + fov * 0.6
                                + (angle - 45.).abs() * 0.12
                                + xoffset.abs();
                            if best.as_ref().is_none_or(|p| score < p.0) {
                                best = Some((score, pose));
                            }
                        }
                    }
                }
            }
        }
        let (_, pose) = best.context(
            "no fitted oblique view can show both complete terrain extents and clear crest rays",
        )?;
        pose.check()?;
        let eye = Vec3::from_array(pose.position);
        let ground = sample(scene, [eye.x as f64, eye.y as f64])?.z;
        let screen_box = |points: &[Vec3]| {
            let mut b = [1_f32, 1., 0., 0.];
            for p in points {
                let uv = project(&pose, *p).unwrap().uv;
                b = [
                    b[0].min(uv[0]),
                    b[1].min(uv[1]),
                    b[2].max(uv[0]),
                    b[3].max(uv[1]),
                ];
            }
            [
                b[0] * width as f32,
                b[1] * height as f32,
                b[2] * width as f32,
                b[3] * height as f32,
            ]
        };
        let projections=features.iter().map(|f| {
            let p=project(&pose,f.crest).unwrap();
            let r=project(&pose,f.reference).unwrap();
            let packed_orthometric=f.reference.z as f64+vertical;
            let source_anchor_error=packed_orthometric-f.expected_peak_m;
            let relief=f.crest.z-f.min;
            json!({"name":f.name,"source_extent_local_m":f.bounds,"extent_sample_count":f.points.len(),
                "full_extent_in_frame_with_margin":true,"screen_box_px":screen_box(&f.points),
                "packed_peak_local_m":f.crest.to_array(),"packed_relief_min_to_peak_m":relief,
                "reference_orthometric_m":f.expected_peak_m,
                "packed_at_reference_orthometric_m":packed_orthometric,
                "packed_minus_reference_m":source_anchor_error,
                "passes_diagnostic_height_gate":source_anchor_error.abs()<=12. && relief>=8.,
                "packed_peak_px":[p.uv[0]*width as f32,p.uv[1]*height as f32],
                "source_anchor_on_pack_local_m":f.reference.to_array(),
                "source_anchor_on_pack_px":[r.uv[0]*width as f32,r.uv[1]*height as f32],
                "terrain_ray_clearance_m":terrain_clearance(scene,eye,f.crest),
                "source_anchor_ray_clearance_m":terrain_clearance(scene,eye,f.reference)})
        }).collect::<Vec<_>>();
        let report = json!({"format":"twinview-regional-overview-report/1","camera":pose,
            "height_above_packed_ground_m":eye.z-ground,"campus_screen_box_px":screen_box(&campus),
            "source":cfg.source,"footprints":projections,
            "packed_vertical_datum":datum,
            "passes_diagnostic_height_gate":projections.iter().all(|p|p["passes_diagnostic_height_gate"]==true),
            "diagnostic_gate":"At each source summit anchor, packed EGM2008 height agrees within 12 m, and packed sampled relief within each body is at least 8 m. This generous screening gate is not field accuracy or datum calibration.",
            "limits":"Coverage is sampled on the rendered terrain mesh; 8 m terrain-only crest-ray samples are not a claim of airspace, built-object occlusion, or visible backslopes. Use the actual image as independent visual evidence."});
        Ok(Self { pose, report })
    }
    pub fn write(&self, dir: &Path) -> Result<()> {
        fs::create_dir_all(dir)?;
        fs::write(
            dir.join("overview-camera.json"),
            serde_json::to_vec_pretty(&self.pose)?,
        )?;
        fs::write(
            dir.join("overview-audit.json"),
            serde_json::to_vec_pretty(&self.report)?,
        )?;
        Ok(())
    }
    pub fn capture(
        &self,
        instance: &wgpu::Instance,
        mut scene: Scene,
        mut file: File,
        sun: Vec3,
        grade: Grade,
        dir: &Path,
    ) -> Result<()> {
        let cam = &self.pose;
        let mut bytes = 0;
        // Capture settled content independently from the replay clocks.
        visible(&mut scene, cam, &mut file, &mut bytes, usize::MAX)?;
        let (mut r, _) = pollster::block_on(Renderer::create(
            instance, None, &scene, cam.width, cam.height,
        ))?;
        r.set_grade(grade);
        r.reload(&scene);
        let out = tex(&r, cam.width, cam.height);
        r.draw(&out.create_view(&Default::default()), cam, sun, 0.);
        let path = dir.join("overview.png");
        save(
            &r,
            &out,
            cam.width,
            cam.height,
            path.to_str().context("non-UTF-8 output path")?,
        )?;
        fs::write(
            dir.join("overview-render.json"),
            serde_json::to_vec_pretty(
                &json!({"adapter":r.adapter_name,"pack_bytes_read_for_visible_detail":bytes,
                "geometry_buffer_bytes":r.geometry_budget().total(),"viewport":[cam.width,cam.height]}),
            )?,
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipped_points_behind_the_camera_do_not_pass() {
        let camera = view(Vec3::new(0., -900., 900.), Vec3::ZERO, 66., 960, 540);
        assert!(inside(project(&camera, Vec3::ZERO).unwrap()));
        assert!(project(&camera, Vec3::new(0., -1000., 1000.)).is_none());
        assert!(!inside(project(&camera, Vec3::new(5000., 0., 0.)).unwrap()));
    }
}
