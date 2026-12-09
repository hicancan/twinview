//! Screen-space quality policy shared by render hosts. Geometry error is a
//! producer measurement in metres, not inferred from asset size or category.
use crate::scene::Camera;
use glam::{Quat, Vec3};

/// Target maximum displacement in presentation pixels before refining a tile.
/// Separate exit threshold resists churn as a tile crosses the same contour.
pub const REFINE_ENTER_PX: f32 = 2.0;
pub const REFINE_EXIT_PX: f32 = 1.5;

#[derive(Clone, Copy, Debug)]
pub struct ScreenError {
    eye: Vec3,
    world_to_view: Quat,
    focal_px: f32,
    near_m: f32,
}

impl ScreenError {
    /// Use presentation camera dimensions, not dynamic raster dimensions; GPU
    /// fill-rate pressure must not repeatedly load and evict geometry.
    pub fn from_camera(camera: &Camera) -> Self {
        Self {
            eye: Vec3::from_array(camera.position),
            world_to_view: Quat::from_array(camera.quaternion).normalize().conjugate(),
            focal_px: camera.height as f32 / (2. * (camera.fov_v_deg.to_radians() * 0.5).tan()),
            near_m: camera.near_m(),
        }
    }

    /// Conservative bound for the displacement of projected points in a world
    /// AABB (xmin,ymin,zmin,xmax,ymax,zmax). Do frustum culling separately.
    /// `error_m` must bound both directions of the source/representative surface
    /// error; expand the bounds to include both representations if necessary.
    pub fn projected_pixels(self, bounds: [f32; 6], error_m: f32) -> f32 {
        let [x0, y0, z0, x1, y1, z1] = bounds;
        if !error_m.is_finite()
            || error_m < 0.
            || !bounds.into_iter().all(f32::is_finite)
            || x0 > x1
            || y0 > y1
            || z0 > z1
        {
            return f32::INFINITY;
        }
        if error_m == 0. {
            return 0.;
        }
        let mut nearest = f32::INFINITY;
        let mut max_radius = 0_f32;
        for x in [x0, x1] {
            for y in [y0, y1] {
                for z in [z0, z1] {
                    let p = self.world_to_view * (Vec3::new(x, y, z) - self.eye);
                    nearest = nearest.min(-p.z);
                    max_radius = max_radius.max(p.x.hypot(p.y));
                }
            }
        }
        if nearest - error_m <= self.near_m {
            // The perturbation can cross the near plane and change visibility.
            return f32::INFINITY;
        }
        // For p = (x,y,depth) and ||delta|| <= error, the displacement
        // numerator is delta.xy - (p.xy/depth)*delta.depth. The operator norm
        // of [I | -p.xy/depth] is sqrt(1 + (radius/depth)^2).
        let normalized_radius = max_radius / nearest;
        self.focal_px * error_m * normalized_radius.hypot(1.) / (nearest - error_m)
    }
}

pub fn refine(projected_pixels: f32, was_refined: bool) -> bool {
    let threshold = if was_refined {
        REFINE_EXIT_PX
    } else {
        REFINE_ENTER_PX
    };
    !projected_pixels.is_finite() || projected_pixels > threshold
}

/// Interactive presentation target, irrespective of pixels, LOD or platform.
pub const FRAME_TARGET_MS: f64 = 1000. / 60.;
pub const MIN_RASTER_SCALE: f32 = 0.50;

const WINDOW: usize = 12;
const DOWN_INTERVAL_MS: f64 = 450.;
const UP_INTERVAL_MS: f64 = 1100.;
const IGNORE_GAP_MS: f64 = 250.;

/// Stateful controller over measured presentation intervals. The cadence is
/// sampled from real presented-frame timestamps, not callback CPU time and
/// not a GPU time estimate. Long host pauses discard the current evidence.
#[derive(Clone, Debug)]
pub struct FrameBudget {
    scale: f32,
    previous_ms: Option<f64>,
    last_change_ms: f64,
    previous_was_gap: bool,
    next: usize,
    count: usize,
    intervals_ms: [f64; WINDOW],
}

impl Default for FrameBudget {
    fn default() -> Self {
        Self {
            scale: 1.,
            previous_ms: None,
            last_change_ms: f64::NEG_INFINITY,
            previous_was_gap: false,
            next: 0,
            count: 0,
            intervals_ms: [0.; WINDOW],
        }
    }
}

impl FrameBudget {
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Use after a visibility change, suspension or explicit renderer pause.
    /// Keep the last scale: showing a slow view again shouldn't spike fill.
    pub fn reset_timing(&mut self) {
        self.previous_ms = None;
        self.last_change_ms = f64::NEG_INFINITY;
        self.previous_was_gap = false;
        self.next = 0;
        self.count = 0;
    }

    /// Observe frame-start time in monotonic milliseconds. Returns the current
    /// linear raster scale; noninteractive/offline renders can omit observation.
    pub fn observe(&mut self, now_ms: f64) -> f32 {
        if !now_ms.is_finite() {
            return self.scale;
        }
        let Some(previous_ms) = self.previous_ms.replace(now_ms) else {
            return self.scale;
        };
        let elapsed_ms = now_ms - previous_ms;
        if elapsed_ms <= 0. {
            self.reset_timing();
            self.previous_ms = Some(now_ms);
            return self.scale;
        }
        let gap = elapsed_ms > IGNORE_GAP_MS;
        if gap && !self.previous_was_gap {
            self.reset_timing();
            self.previous_ms = Some(now_ms);
            self.previous_was_gap = true;
            return self.scale;
        }
        self.previous_was_gap = gap;
        // One long gap is likely a pause; continuous long frames are real
        // overload. Cap those intervals for stable feedback on slow devices.
        self.intervals_ms[self.next] = elapsed_ms.min(IGNORE_GAP_MS);
        self.next = (self.next + 1) % WINDOW;
        self.count = (self.count + 1).min(WINDOW);
        if self.count < WINDOW {
            return self.scale;
        }

        let mut times = self.intervals_ms;
        times.sort_unstable_by(f64::total_cmp);
        let elapsed_since_change = now_ms - self.last_change_ms;
        // Require sustained pressure. The high quantile alone would make a
        // few sporadic non-render stalls consume resolution.
        let next = if times[WINDOW / 2] > FRAME_TARGET_MS * 1.12
            && elapsed_since_change >= DOWN_INTERVAL_MS
        {
            // Pixel cost grows with area. Dampen the area correction when a
            // miss could also come from CPU, geometry or a fixed-cost pass.
            let pressure = (FRAME_TARGET_MS / times[WINDOW / 2]).powf(0.25) as f32;
            (self.scale * pressure.clamp(0.85, 0.98)).max(MIN_RASTER_SCALE)
        } else if times[WINDOW - 3] <= FRAME_TARGET_MS * 1.05
            && elapsed_since_change >= UP_INTERVAL_MS
        {
            (self.scale + 0.045).min(1.)
        } else {
            self.scale
        };
        if next != self.scale {
            self.scale = next;
            self.last_change_ms = now_ms;
            // A fresh window must measure a comparable raster size.
            self.count = 0;
            self.next = 0;
        }
        self.scale
    }
}

/// Backing allocations only change after a meaningful scale change. Each
/// dimension is independently rounded, including odd-sized host viewports.
pub fn raster_size(width: u32, height: u32, scale: f32) -> (u32, u32) {
    if !scale.is_finite() || scale >= 1. {
        return (width.max(1), height.max(1));
    }
    let scale = scale.max(MIN_RASTER_SCALE);
    let dim = |size: u32| ((size as f32 * scale).round() as u32).max(1);
    (dim(width), dim(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera(height: u32) -> Camera {
        Camera {
            far_m: Camera::DEFAULT_FAR_M,
            position: [0.; 3],
            quaternion: [0., 0., 0., 1.],
            width: height * 2,
            height,
            fov_v_deg: 60.,
            center_offset: [0.15, -0.25],
        }
    }

    #[test]
    fn projects_orthogonal_and_off_axis_displacement_conservatively() {
        let c = camera(980);
        let projection = c.vp();
        let px = |p: Vec3| {
            let clip = projection * p.extend(1.);
            [
                clip.x / clip.w * c.width as f32 * 0.5,
                clip.y / clip.w * c.height as f32 * 0.5,
            ]
        };
        let lod = ScreenError::from_camera(&c);
        for z in [-100., -20., -3.] {
            for x in [-6., 0., 6.] {
                let p = Vec3::new(x, 1., z);
                let bound = lod.projected_pixels([x, 1., z, x, 1., z], 0.3);
                let reference = px(p);
                for delta in [
                    Vec3::X,
                    Vec3::Y,
                    Vec3::Z,
                    Vec3::new(-1., 2., -3.).normalize(),
                ] {
                    let observed = px(p + 0.3 * delta);
                    assert!(
                        (observed[0] - reference[0]).hypot(observed[1] - reference[1]) <= bound
                    );
                }
            }
        }
    }

    #[test]
    fn independent_pixel_and_geometry_budgets() {
        let lod = ScreenError::from_camera(&camera(800));
        let point = [0., 0., -100., 0., 0., -100.];
        let near = lod.projected_pixels([0., 0., -0.6, 0., 0., -0.6], 0.2);
        assert!(near.is_infinite());
        assert!(lod.projected_pixels([0.; 6], -0.1).is_infinite());
        assert_eq!(lod.projected_pixels(point, 0.), 0.);
        let error = lod.projected_pixels(point, 0.25);
        assert!(!refine(error, false) && refine(error, true));
        assert!(refine(
            ScreenError::from_camera(&camera(1600)).projected_pixels(point, 0.25),
            false
        ));
    }

    fn frames(policy: &mut FrameBudget, time: &mut f64, n: usize, step: f64) {
        for _ in 0..n {
            *time += step;
            policy.observe(*time);
        }
    }

    #[test]
    fn a_sequence_of_very_slow_frames_is_not_mistaken_for_inactivity() {
        let mut p = FrameBudget::default();
        let mut t = 0.;
        frames(&mut p, &mut t, 3, 16.67);
        frames(&mut p, &mut t, 1, 750.);
        assert_eq!(p.scale(), 1.);
        frames(&mut p, &mut t, 20, 350.);
        assert!(p.scale() < 1.);
    }

    #[test]
    fn ignores_outliers_bounds_overload_and_recovers_gradually() {
        let mut p = FrameBudget::default();
        let mut t = 0.;
        for _ in 0..8 {
            frames(&mut p, &mut t, 11, 16.667);
            frames(&mut p, &mut t, 1, 60.);
        }
        assert_eq!(p.scale(), 1.);
        frames(&mut p, &mut t, 65, 33.333);
        assert!((MIN_RASTER_SCALE..0.9).contains(&p.scale()));
        frames(&mut p, &mut t, 300, 40.);
        assert_eq!(p.scale(), MIN_RASTER_SCALE);
        frames(&mut p, &mut t, 1, 600.);
        frames(&mut p, &mut t, 5, 16.667);
        assert_eq!(p.scale(), MIN_RASTER_SCALE);
        frames(&mut p, &mut t, 100, 16.667);
        assert!((MIN_RASTER_SCALE..0.7).contains(&p.scale()));
        frames(&mut p, &mut t, 900, 16.667);
        assert_eq!(p.scale(), 1.);
        assert_eq!(raster_size(961, 541, 0.5), (481, 271));
    }
}
