//! Fixed laboratory replay for the authored campus axis. No app input or screenshot
//! readback is part of the performance clock.
use super::native::{save, tex, visible};
use anyhow::{ensure, Context, Result};
use glam::{DVec2, Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    path::Path,
    time::Instant,
};
use twinview::{
    camera::CameraModel,
    gpu::{Grade, Renderer},
    scene::{Camera, Scene},
};

#[derive(Deserialize)]
pub struct Config {
    format: String,
    axis_index: usize,
    points: Vec<[f64; 2]>,
}
#[derive(Serialize)]
pub struct Sample {
    index: usize,
    simulation_s: f32,
    phase: &'static str,
    landmark: Option<&'static str>,
    ground_m: f64,
    height_agl_m: f32,
    pose: Camera,
}
pub struct Plan {
    frames: Vec<Sample>,
    distance_m: f64,
}
impl Plan {
    pub fn read(path: &Path, scene: &Scene, width: u32, height: u32, hz: u32) -> Result<Self> {
        let route: Config = serde_json::from_slice(&fs::read(path)?)?;
        let model = CameraModel::from_scene(scene)?;
        Self::from_xy(
            route,
            width,
            height,
            hz,
            |p| model.local_xy(p),
            |p| scene.terrain().height(p),
        )
    }
    fn from_xy(
        route: Config,
        width: u32,
        height: u32,
        hz: u32,
        local_xy: impl Fn([f64; 2]) -> Option<[f64; 2]>,
        terrain: impl Fn([f64; 2]) -> Option<f64>,
    ) -> Result<Self> {
        ensure!(
            route.format == "twinview-axis-route/1"
                && route.points.len() >= 3
                && route.axis_index > 0
                && route.axis_index + 1 < route.points.len(),
            "invalid axis route"
        );
        ensure!(
            (1..=60).contains(&hz),
            "axis sample rate must be 1 through 60"
        );
        let points = route
            .points
            .into_iter()
            .map(|p| {
                local_xy(p)
                    .map(DVec2::from_array)
                    .filter(|p| p.is_finite())
                    .context("invalid route coordinates")
            })
            .collect::<Result<Vec<_>>>()?;
        let mut distances = vec![0.0];
        for p in points.windows(2) {
            let leg = p[0].distance(p[1]);
            ensure!(
                leg.is_finite() && leg > 1e-6,
                "zero-length or invalid axis segment"
            );
            distances.push(distances.last().unwrap() + leg);
        }
        // Four metres outside the authored door prevents rendering from inside the wall.
        let distance_m = distances.last().unwrap() - 4.;
        ensure!(
            distance_m > distances[route.axis_index],
            "axis must precede the library approach"
        );
        let walk = |s: f64| {
            let i = distances.partition_point(|d| *d <= s).min(points.len() - 1);
            if i == 0 {
                return points[0];
            }
            points[i - 1].lerp(
                points[i],
                (s - distances[i - 1]) / (distances[i] - distances[i - 1]),
            )
        };
        let steps = 16 * hz;
        let rise = 8 * hz;
        let mut frames = Vec::new();
        for i in 0..=(2 * steps + rise) {
            let (s, climb, phase, landmark) = match i {
                0 => (0., 0., "gate-axis", Some("gate")),
                x if x < steps => (
                    distances[route.axis_index] * x as f64 / steps as f64,
                    0.,
                    "gate-axis",
                    None,
                ),
                x if x == steps => (
                    distances[route.axis_index],
                    0.,
                    "axis-library",
                    Some("axis"),
                ),
                x if x < 2 * steps => {
                    let midpoint = distances[route.axis_index];
                    (
                        midpoint + (distance_m - midpoint) * (x - steps) as f64 / steps as f64,
                        0.,
                        "axis-library",
                        None,
                    )
                }
                x if x == 2 * steps => (distance_m, 0., "axis-library", Some("library")),
                x => {
                    let t = (x - 2 * steps) as f32 / rise as f32;
                    (
                        distance_m,
                        t * t * (3. - 2. * t),
                        "ascent",
                        if x == 2 * steps + rise {
                            Some("500m")
                        } else {
                            None
                        },
                    )
                }
            };
            let p = walk(s);
            let ground_m = terrain(p.to_array())
                .with_context(|| format!("no terrain at route sample {i}: {p}"))?;
            ensure!(ground_m.is_finite(), "non-finite terrain at sample {i}");
            let approach = walk((s - 4.).max(0.));
            let lead = walk((s + 12.).min(*distances.last().unwrap()));
            let heading = (lead - approach).normalize();
            let tilt = (-3_f32 - 71. * climb).to_radians();
            let flat = Vec3::new(heading.x as f32, heading.y as f32, 0.);
            let forward = flat * tilt.cos() + Vec3::Z * tilt.sin();
            let right = flat.cross(Vec3::Z).normalize();
            let up = right.cross(forward).normalize();
            let rotation = Quat::from_mat3(&Mat3::from_cols(right, up, -forward)).normalize();
            let height_agl_m = 1.68 + (500. - 1.68) * climb;
            let pose = Camera {
                far_m: Camera::DEFAULT_FAR_M,
                position: [p.x as f32, p.y as f32, ground_m as f32 + height_agl_m],
                quaternion: rotation.to_array(),
                fov_v_deg: 71.,
                width,
                height,
                center_offset: [0.; 2],
            };
            pose.check()?;
            frames.push(Sample {
                index: i as usize,
                simulation_s: i as f32 / hz as f32,
                phase,
                landmark,
                ground_m,
                height_agl_m,
                pose,
            });
        }
        Ok(Self { frames, distance_m })
    }
    pub fn write(&self, dir: &Path) -> Result<()> {
        fs::create_dir_all(dir)?;
        write_json(
            dir.join("poses.json").as_path(),
            &json!({"format":"twinview-axis-poses/1","route_length_m":self.distance_m,"frames":self.frames}),
        )
    }
    pub fn first(&self) -> &Camera {
        &self.frames[0].pose
    }
}

fn write_json(path: &Path, data: &Value) -> Result<()> {
    let mut encoded = serde_json::to_vec_pretty(data)?;
    encoded.push(b'\n');
    fs::write(path, encoded).with_context(|| format!("write {}", path.display()))
}
pub struct Replay<'a> {
    pub instance: &'a wgpu::Instance,
    pub scene: Scene,
    pub file: File,
    pub eager_wire_bytes: u64,
    pub manifest: &'a str,
    pub first_start: Instant,
    pub sun: Vec3,
    pub iso: &'a str,
    pub grade: Grade,
}

impl Replay<'_> {
    pub fn timing(mut self, plan: &Plan, dir: &Path) -> Result<()> {
        let cam = plan.first();
        let (mut r, _) = pollster::block_on(Renderer::create(
            self.instance,
            None,
            &self.scene,
            cam.width,
            cam.height,
        ))?;
        r.set_grade(self.grade);
        let out = tex(&r, cam.width, cam.height);
        let target = out.create_view(&Default::default());
        let manifest_bytes = self.manifest.len() as u64;
        let mut bytes = manifest_bytes + self.eager_wire_bytes;
        let mut results = Vec::with_capacity(plan.frames.len());
        let mut first_eager_ms = 0.;
        for (i, f) in plan.frames.iter().enumerate() {
            let frame_start = Instant::now();
            let before = bytes;
            if i != 0
                && visible(
                    &mut self.scene,
                    &f.pose,
                    &mut self.file,
                    &mut bytes,
                    usize::MAX,
                )?
            {
                r.reload(&self.scene);
            }
            let stream_cpu_ms = frame_start.elapsed().as_secs_f64() * 1000.;
            let draw = Instant::now();
            // Freeze procedural animation: time-varying water is not a geometry/LOD flicker.
            let calls = r.draw(&target, &f.pose, self.sun, 0.);
            r.device.poll(wgpu::Maintain::Wait);
            let draw_fenced_ms = draw.elapsed().as_secs_f64() * 1000.;
            let frame_ms = frame_start.elapsed().as_secs_f64() * 1000.;
            if i == 0 {
                first_eager_ms = self.first_start.elapsed().as_secs_f64() * 1000.;
            }
            let geometry = r.geometry_budget();
            results.push(json!({"index":f.index,"simulation_s":f.simulation_s,
                "phase":f.phase,"landmark":f.landmark,"frame_ms":frame_ms,
                "stream_cpu_ms":stream_cpu_ms,"draw_fenced_ms":draw_fenced_ms,
                "scene_wire_bytes_read_this_frame":bytes-before,"cumulative_scene_wire_bytes":bytes,
                "loaded_chunks":self.scene.loaded().count(),"geometry_bytes":geometry.total(),"draw_calls":calls}));
        }
        write_json(
            &dir.join("timing.json"),
            &json!({"format":"twinview-axis-timing/1",
            "adapter":r.adapter_name,"clock":"Elapsed CPU + wgpu Device::poll(Maintain::Wait), not a display interval",
            "streaming":"Native Scene::visible then Renderer::reload; frame zero is eager-only",
            "first_eager_from_entry_ms": first_eager_ms,
            "scene_pack_on_disk_bytes":self.file.metadata()?.len(),
            "manifest_bytes":manifest_bytes,"eager_wire_bytes":self.eager_wire_bytes,
            "scene_wire_bytes_read":bytes,"iso_time": self.iso,"t_s":0.,
            "size":[cam.width,cam.height],"frames":results}),
        )
    }

    pub fn visuals(mut self, plan: &Plan, dir: &Path) -> Result<()> {
        drop(self.scene);
        let cam = plan.first();
        let mut bytes = 0;
        for f in plan.frames.iter().filter(|f| f.landmark.is_some()) {
            let key = f.landmark.unwrap();
            // Rebuild the cold detail state for each independent stationary probe.
            let m = serde_json::from_str::<twinview::scene::Manifest>(self.manifest)?;
            let eager = m.eager.read(&mut self.file)?;
            let mut scene = Scene::from_manifest(m, &eager)?;
            let (mut r, _) = pollster::block_on(Renderer::create(
                self.instance,
                None,
                &scene,
                cam.width,
                cam.height,
            ))?;
            r.set_grade(self.grade);
            let out = tex(&r, cam.width, cam.height);
            let target = out.create_view(&Default::default());
            for i in 0..12 {
                if i != 0 && visible(&mut scene, &f.pose, &mut self.file, &mut bytes, 1)? {
                    r.reload(&scene);
                }
                r.draw(&target, &f.pose, self.sun, 0.);
                let path = dir.join(format!("{key}-probe-{i:02}.png"));
                save(
                    &r,
                    &out,
                    cam.width,
                    cam.height,
                    path.to_str().context("non-UTF-8 output path")?,
                )?;
            }
            if visible(&mut scene, &f.pose, &mut self.file, &mut bytes, usize::MAX)? {
                r.reload(&scene);
            }
            r.draw(&target, &f.pose, self.sun, 0.);
            let path = dir.join(format!("{key}.png"));
            save(
                &r,
                &out,
                cam.width,
                cam.height,
                path.to_str().context("non-UTF-8 output path")?,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_uses_same_ground_and_a_true_500m_agl() {
        let route = Config {
            format: "twinview-axis-route/1".into(),
            axis_index: 1,
            points: vec![[0., 0.], [0., 30.], [0., 80.]],
        };
        let plan = Plan::from_xy(route, 960, 540, 2, Some, |p| Some(p[1] * 0.1)).unwrap();
        let keys: Vec<_> = plan
            .frames
            .iter()
            .filter(|f| f.landmark.is_some())
            .collect();
        assert_eq!(
            keys.iter().map(|f| f.landmark.unwrap()).collect::<Vec<_>>(),
            ["gate", "axis", "library", "500m"]
        );
        assert!((keys[2].pose.position[2] - 9.28).abs() < 0.001);
        assert!((keys[3].pose.position[2] - 507.6).abs() < 0.001);
        assert_eq!(keys[3].simulation_s, 40.);
        assert!(keys[3].height_agl_m == 500.);
        assert!(plan
            .frames
            .windows(2)
            .all(|w| w[0].simulation_s < w[1].simulation_s));
    }
}
