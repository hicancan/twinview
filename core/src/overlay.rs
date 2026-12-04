//! Campus overlay inputs and geometry, shared by the native and browser backends.
//! Coordinates supplied by the caller are the existing model.json WGS84 geometry.
use crate::{
    doors::{DoorAperture, FRAME_M},
    scene::{Camera, Scene},
};
use anyhow::{bail, ensure, Context, Result};
use bytemuck::{Pod, Zeroable};
use glam::{DVec2, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub type LngLat = [f64; 2];

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", content = "coordinates")]
pub enum FloorGeometry {
    Polygon(Vec<Vec<LngLat>>),
    MultiPolygon(Vec<Vec<Vec<LngLat>>>),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FloorRoom {
    pub id: String,
    pub geometry: FloorGeometry,
    pub color: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FloorCore {
    pub kind: String,
    pub geometry: FloorGeometry,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FloorInput {
    pub building: String,
    pub level: u32,
    pub plate: FloorGeometry,
    pub rooms: Vec<FloorRoom>,
    pub cores: Vec<FloorCore>,
    pub shell: Option<FloorGeometry>,
    pub height_m: Option<f32>,
    pub levels: Option<u32>,
    pub model_color: Option<String>,
    pub slab_color: Option<String>,
    pub core_color: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RoutePalette {
    pub line: String,
    pub casing: String,
    pub alternative: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct RouteWidths {
    /// Pixel width at zoom 14 and 18, respectively. Intermediate zooms interpolate.
    pub line: [f32; 2],
    pub casing: [f32; 2],
    pub alternative: [f32; 2],
}
impl Default for RouteWidths {
    fn default() -> Self {
        Self {
            line: [2.6, 6.5],
            casing: [5., 11.],
            alternative: [3., 7.],
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RouteStyle {
    pub day: RoutePalette,
    pub night: RoutePalette,
    pub widths: Option<RouteWidths>,
}
impl Default for RouteStyle {
    fn default() -> Self {
        let palette = |line: &str, casing: &str, alternative: &str| RoutePalette {
            line: line.into(),
            casing: casing.into(),
            alternative: alternative.into(),
        };
        Self {
            day: palette("#1F6FEB", "#FFFFFF", "#A9C7F7"),
            night: palette("#5B9BFF", "#141619", "#2F4A73"),
            widths: None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RouteInput {
    pub routes: Vec<Vec<RoutePoint>>,
    pub chosen: usize,
    pub style: Option<RouteStyle>,
}

/// A legacy path point is ground-draped. A level node keeps its declared
/// campus altitude through rooms, stairs and lifts (level zero is outdoors).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum RoutePoint {
    Ground(LngLat),
    Level {
        position: LngLat,
        level: i32,
        #[serde(rename = "heightM", alias = "height_m", alias = "z")]
        height_m: f32,
        building: Option<String>,
    },
}
impl From<LngLat> for RoutePoint {
    fn from(value: LngLat) -> Self {
        Self::Ground(value)
    }
}
impl RoutePoint {
    fn local(self, origin: [f64; 2]) -> Result<(DVec2, Option<f32>)> {
        match self {
            Self::Ground(point) => Ok((xy(point, origin)?, None)),
            Self::Level {
                position,
                level,
                height_m,
                ..
            } => {
                ensure!(
                    (-256..=256).contains(&level)
                        && height_m.is_finite()
                        && height_m.abs() <= 2_000.,
                    "invalid route level or campus altitude"
                );
                Ok((xy(position, origin)?, (level != 0).then_some(height_m)))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PickedEntity {
    pub building: String,
    pub room: Option<String>,
}

pub(crate) fn rgb(hex: &str) -> Result<[f32; 3]> {
    let h = hex
        .strip_prefix('#')
        .filter(|h| h.len() == 6 && h.is_ascii())
        .context("overlay color must use #RRGGBB")?;
    let v = u32::from_str_radix(h, 16).context("invalid #RRGGBB overlay color")?;
    Ok([
        (v >> 16) as f32 / 255.,
        ((v >> 8) & 255) as f32 / 255.,
        (v & 255) as f32 / 255.,
    ])
}

// Same EPSG:32650 transverse Mercator as web/camera.mjs. Keep f64 until the
// manifest origin is subtracted; f32 northings would quantize small rooms.
pub(crate) fn xy(point: LngLat, origin: [f64; 2]) -> Result<DVec2> {
    let [lon, lat] = point;
    ensure!(
        lon.is_finite() && (114. ..=120.).contains(&lon) && (0. ..=84.).contains(&lat),
        "overlay coordinates are outside WGS84 UTM zone 50N"
    );
    let (l, t) = ((lon - 117.).to_radians(), lat.to_radians());
    const R: f64 = 6_378_137.;
    const F: f64 = 1. / 298.257_223_563;
    const E2: f64 = F * (2. - F);
    const E4: f64 = E2 * E2;
    const E6: f64 = E4 * E2;
    const EP: f64 = E2 / (1. - E2);
    let (s, c) = t.sin_cos();
    let (n, q, cc, a) = (
        R / (1. - E2 * s * s).sqrt(),
        t.tan().powi(2),
        EP * c * c,
        c * l,
    );
    let m = R
        * ((1. - E2 / 4. - 3. * E4 / 64. - 5. * E6 / 256.) * t
            - (3. * E2 / 8. + 3. * E4 / 32. + 45. * E6 / 1024.) * (2. * t).sin()
            + (15. * E4 / 256. + 45. * E6 / 1024.) * (4. * t).sin()
            - 35. * E6 / 3072. * (6. * t).sin());
    let x = 500_000.
        + 0.9996
            * n
            * (a + (1. - q + cc) * a.powi(3) / 6.
                + (5. - 18. * q + q * q + 72. * cc - 58. * EP) * a.powi(5) / 120.);
    let y = 0.9996
        * (m + n
            * t.tan()
            * (a * a / 2.
                + (5. - q + 9. * cc + 4. * cc * cc) * a.powi(4) / 24.
                + (61. - 58. * q + q * q + 600. * cc - 330. * EP) * a.powi(6) / 720.));
    Ok(DVec2::new(x - origin[0], y - origin[1]))
}

const MAX_FLOOR_POINTS: usize = 65_536;
const SLAB_HEIGHT: f32 = 0.18;
// 0/1 still select the old part endpoints. Other values encode exact
// height offsets above a registered floor, in tenths of a millimetre.
const EXTRA_HEIGHT_SCALE: f32 = 10_000.;
fn offset_z(m: f64) -> u32 {
    2 + (m * f64::from(EXTRA_HEIGHT_SCALE)).round() as u32
}
fn floor_vertex_z(alt: [f32; 4], top: u32) -> f32 {
    if top < 2 {
        alt[top as usize]
    } else {
        alt[0] + (top - 2) as f32 / EXTRA_HEIGHT_SCALE
    }
}
pub(crate) const LID_MAX_RISE: f32 = 22.;
pub(crate) const LID_VISIBLE: f32 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Part {
    Lower = 0,
    Slab = 1,
    Room = 2,
    Core = 3,
    Lid = 4,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct FloorVertex {
    pub xy: [f32; 2],
    pub color: [f32; 3],
    pub part: u32,
    pub top: u32,
    pub normal: [f32; 3],
}

pub(crate) struct FloorMesh {
    pub vertices: Vec<FloorVertex>,
    pub solid_count: u32,
    pub building: u16,
    pub building_id: String,
    pub room_ids: Vec<String>,
    pub canonical_rooms: Vec<Option<u16>>,
    pub level: u32,
    /// One optional room index per triangle, in GPU draw order.
    room: Vec<Option<u32>>,
    pub building_base: f32,
    height: f32,
    storey: f32,
    room_wall: f32,
    registered_floor: bool,
    pub base: f32,
    pub lift: f32,
    pub lid: f32,
}

impl FloorMesh {
    pub fn new(scene: &Scene, input: FloorInput) -> Result<Self> {
        let building = scene
            .manifest
            .buildings
            .iter()
            .position(|b| b == &input.building)
            .and_then(|i| u16::try_from(i).ok())
            .filter(|&i| i != u16::MAX)
            .context("unknown overlay building")?;
        let (building_base, packed_height) = scene
            .overlay_building_range(building)
            .context("building has no canonical eager shell")?;
        let height = input.height_m.unwrap_or(packed_height);
        // Clients already have the exact model.json height/levels. When those
        // measurements are unavailable, use the packed height and standard
        // storey estimate rather than assigning absolute or ground-level Z.
        let levels = input
            .levels
            .unwrap_or_else(|| (height / 3.4).round().max(1.) as u32);
        ensure!(
            height.is_finite()
                && height > 0.
                && height < 600.
                && levels > 0
                && levels <= 256
                && (1..=levels).contains(&input.level),
            "invalid overlay building height, level count or floor level"
        );
        let storey = height / levels as f32;
        let room_wall = (storey * 0.42).max(1.3);
        let registry = scene.manifest.doors.as_ref();
        let floor_apertures: Vec<_> = registry
            .into_iter()
            .flat_map(|r| &r.apertures)
            .filter(|d| d.building == input.building && d.level == input.level as i32)
            .collect();
        let registered_base = floor_apertures
            .first()
            .map(|d| d.base_m as f32 - building_base);
        if let Some(base) = registered_base {
            ensure!(
                (-0.01..=height).contains(&base)
                    && floor_apertures
                        .iter()
                        .all(|d| (d.base_m as f32 - building_base - base).abs() <= 0.01),
                "inconsistent registered overlay floor height"
            );
        }
        let mut f = Self {
            vertices: Vec::new(),
            solid_count: 0,
            building,
            building_id: input.building,
            room_ids: Vec::new(),
            canonical_rooms: Vec::new(),
            level: input.level,
            room: Vec::new(),
            building_base,
            height,
            storey,
            room_wall,
            registered_floor: registered_base.is_some(),
            base: registered_base
                .map(|b| b.max(0.))
                .unwrap_or((input.level - 1) as f32 * storey),
            lift: 0.,
            lid: 0.,
        };
        let mut budget = MAX_FLOOR_POINTS;
        let origin = scene.overlay_origin()?;
        let plate = PolygonSet::from_geo(&input.plate, origin, 1., &mut budget)?;
        let shell = input
            .shell
            .as_ref()
            .map(|s| PolygonSet::from_geo(s, origin, 1., &mut budget))
            .transpose()?;
        let model = rgb(input.model_color.as_deref().unwrap_or("#FFFFFF"))?;
        f.extrude(&plate, model, Part::Lower, None);
        f.extrude(
            &plate,
            rgb(input.slab_color.as_deref().unwrap_or("#FAFBFC"))?,
            Part::Slab,
            None,
        );
        let core = rgb(input.core_color.as_deref().unwrap_or("#E3E5E8"))?;
        for c in &input.cores {
            f.extrude(
                &PolygonSet::from_geo(&c.geometry, origin, 1., &mut budget)?,
                core,
                Part::Core,
                None,
            );
        }
        let mut ids = HashSet::new();
        for r in &input.rooms {
            ensure!(
                !r.id.is_empty() && ids.insert(r.id.as_str()),
                "empty or duplicate overlay room ID"
            );
            let i = f.room_ids.len() as u32;
            let apertures: Vec<_> = floor_apertures
                .iter()
                .copied()
                .filter(|d| d.room.as_deref() == Some(r.id.as_str()))
                .collect();
            let fill = rgb(&r.color)?;
            if let (Some(registry), false) = (registry, apertures.is_empty()) {
                let shape = PolygonSet::from_geo(&r.geometry, origin, 1., &mut budget)?;
                ensure!(
                    apertures.iter().all(|d| shape.door_witnesses(d) == 1),
                    "registered doorway does not match overlay room {}",
                    r.id
                );
                let frame = rgb(&scene.manifest.materials[registry.materials.frame].base_color)?;
                let leaf = rgb(&scene.manifest.materials[registry.materials.leaf].base_color)?;
                f.extrude_with_doors(&shape, fill, Part::Room, Some(i), &apertures);
                for d in apertures {
                    f.door_boxes(d, [frame, leaf], i);
                }
            } else {
                f.extrude(
                    &PolygonSet::from_geo(&r.geometry, origin, 0.97, &mut budget)?,
                    fill,
                    Part::Room,
                    Some(i),
                );
            }
            f.room_ids.push(r.id.clone());
            f.canonical_rooms.push(
                scene
                    .manifest
                    .rooms
                    .iter()
                    .position(|id| id == &r.id)
                    .and_then(|i| u16::try_from(i).ok())
                    .filter(|i| *i != u16::MAX),
            );
        }
        f.solid_count = f.vertices.len() as u32;
        f.extrude(shell.as_ref().unwrap_or(&plate), model, Part::Lid, None);
        Ok(f)
    }

    pub fn check_view(&self, lift: f32, lid: f32, base: Option<f32>) -> Result<()> {
        ensure!(
            (0. ..=1.).contains(&lift) && (0. ..=1.).contains(&lid),
            "floor lift and lid must be in [0, 1]"
        );
        ensure!(
            base.is_none_or(|v| (0. ..=self.height).contains(&v)),
            "floor base is outside the building"
        );
        Ok(())
    }

    pub fn set_view(&mut self, lift: f32, lid: f32, base: Option<f32>) -> Result<()> {
        self.check_view(lift, lid, base)?;
        if let Some(base) = base {
            self.base = base;
        }
        self.lift = lift;
        self.lid = lid;
        Ok(())
    }

    pub fn heights(&self) -> [[f32; 4]; 5] {
        let z = self.building_base;
        let at = z + self.base;
        let bottom = if self.registered_floor {
            at - SLAB_HEIGHT
        } else {
            at
        };
        let top = bottom + SLAB_HEIGHT;
        let lift = self.lift * LID_MAX_RISE;
        let lid_base = z + self.base + self.storey + lift;
        [
            if self.registered_floor {
                [z.min(bottom), bottom.max(z + 0.01), 1., 0.]
            } else {
                [z, z + self.base.max(0.01), 1., 0.]
            },
            [bottom, top, 1., 0.],
            [top, top + self.room_wall, 1., 0.],
            [top, top + self.room_wall * 0.5, 1., 0.],
            [
                lid_base,
                (lid_base + 0.01).max(z + self.height + lift),
                self.lid,
                0.,
            ],
        ]
    }

    pub fn room_height(&self) -> f32 {
        self.room_height_at(None)
    }

    pub fn room_height_at(&self, base: Option<f32>) -> f32 {
        self.building_base
            + base.unwrap_or(self.base)
            + self.room_wall
            + if self.registered_floor {
                0.
            } else {
                SLAB_HEIGHT
            }
    }

    pub fn restore_view(&mut self, other: &Self) {
        if other.building == self.building && other.level == self.level {
            // Palette or availability redraws do not restart animations.
            let _ = self.set_view(other.lift, other.lid, Some(other.base));
        }
    }

    fn extrude(&mut self, shape: &PolygonSet, color: [f32; 3], part: Part, id: Option<u32>) {
        self.extrude_with_doors(shape, color, part, id, &[]);
    }

    fn extrude_with_doors(
        &mut self,
        shape: &PolygonSet,
        color: [f32; 3],
        part: Part,
        id: Option<u32>,
        doors: &[&DoorAperture],
    ) {
        let top = doors
            .iter()
            .map(|d| d.height_m + FRAME_M)
            .reduce(f64::max)
            .map_or(1, |h| offset_z(h.max(f64::from(self.room_wall))));
        let mut emit = |triangle: [(Vec2, u32); 3], normal: Vec3| {
            self.vertices.extend(triangle.map(|(xy, top)| FloorVertex {
                xy: xy.to_array(),
                color,
                part: part as u32,
                top,
                normal: normal.to_array(),
            }));
            self.room.push(id);
        };
        for p in &shape.0 {
            for t in p.caps.chunks_exact(3) {
                let (a, mut b, mut c) = (p.points[t[0]], p.points[t[1]], p.points[t[2]]);
                if (b - a).perp_dot(c - a) < 0. {
                    std::mem::swap(&mut b, &mut c);
                }
                emit([(a, top), (b, top), (c, top)], Vec3::Z);
                if matches!(part, Part::Lid | Part::Slab) {
                    emit([(a, 0), (c, 0), (b, 0)], Vec3::NEG_Z);
                }
            }
            for (i, ring) in p.rings.iter().enumerate() {
                let pts = &p.points[ring.clone()];
                let forward = (signed_area(pts) > 0.) == (i == 0);
                for (&a, &b) in pts.iter().zip(pts.iter().cycle().skip(1)) {
                    let (a, b) = if forward { (a, b) } else { (b, a) };
                    let edge = b - a;
                    let outward = Vec2::new(edge.y, -edge.x).normalize_or_zero().extend(0.);
                    let mut wall = |a, b, lo| {
                        emit([(a, lo), (b, lo), (b, top)], outward);
                        emit([(a, lo), (b, top), (a, top)], outward);
                    };
                    let mut splits: Vec<_> = doors
                        .iter()
                        .filter_map(|d| {
                            d.cut_on(a.as_dvec2(), b.as_dvec2())
                                .map(|[l, r]| (l, r, d.height_m))
                        })
                        .collect();
                    splits.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let length = edge.length();
                    let mut prev = a;
                    for (lo, hi, height) in splits {
                        let wide = a + edge * (lo as f32 / length);
                        let narrow = a + edge * (hi as f32 / length);
                        wall(prev, wide, 0);
                        wall(wide, narrow, offset_z(height));
                        prev = narrow;
                    }
                    wall(prev, b, 0);
                }
            }
        }
    }

    fn door_boxes(&mut self, d: &DoorAperture, colors: [[f32; 3]; 2], id: u32) {
        for piece in d.boxes() {
            let ring = d.box_plan(piece).map(|p| p.as_vec2());
            let [low, high] = piece.up.map(offset_z);
            let mut tri = |t: [(Vec2, u32); 3], n: Vec3| {
                self.vertices.extend(t.map(|(xy, top)| FloorVertex {
                    xy: xy.to_array(),
                    top,
                    color: colors[usize::from(piece.is_leaf)],
                    part: Part::Room as u32,
                    normal: n.to_array(),
                }));
                self.room.push(Some(id));
            };
            for (a, b, c) in [(ring[0], ring[1], ring[2]), (ring[0], ring[2], ring[3])] {
                tri([(a, high), (b, high), (c, high)], Vec3::Z);
                tri([(a, low), (c, low), (b, low)], Vec3::NEG_Z);
            }
            for (i, a) in ring.into_iter().enumerate() {
                let b = ring[(i + 1) % 4];
                let dir = b - a;
                let out = Vec2::new(dir.y, -dir.x).normalize().extend(0.);
                tri([(a, low), (b, low), (b, high)], out);
                tri([(a, low), (b, high), (a, high)], out);
            }
        }
    }

    pub fn hit(&self, cam: &Camera, x: f32, y: f32) -> Option<(f32, Option<u32>)> {
        let inv = cam.vp().inverse();
        let n = Vec3::new(2. * x - 1., 1. - 2. * y, Camera::NEAR_DEPTH);
        let near = inv.project_point3(n);
        let far = inv.project_point3(n.with_z(Camera::FAR_DEPTH));
        let dir = (far - near).normalize_or_zero();
        let heights = self.heights();
        self.vertices
            .chunks_exact(3)
            .zip(&self.room)
            .filter(|(t, _)| t[0].part != Part::Lid as u32 || self.lid > LID_VISIBLE)
            .filter_map(|(t, &id)| {
                let point = |v: FloorVertex| {
                    Vec2::from_array(v.xy).extend(floor_vertex_z(heights[v.part as usize], v.top))
                };
                let a = point(t[0]);
                let (e1, e2) = (point(t[1]) - a, point(t[2]) - a);
                let h = dir.cross(e2);
                let det = e1.dot(h); // Match front-face culling in the floor pass.
                if det <= 1e-7 {
                    return None;
                }
                let s = near - a;
                let q = s.cross(e1);
                let (u, v, d) = (s.dot(h) / det, dir.dot(q) / det, e2.dot(q) / det);
                (u >= 0. && v >= 0. && u + v <= 1. && d > 0. && d < (far - near).length())
                    .then_some((d, id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    pub fn entity(&self, id: Option<u32>) -> PickedEntity {
        PickedEntity {
            building: self.building_id.clone(),
            room: id.map(|i| self.room_ids[i as usize].clone()),
        }
    }
}

struct PolygonSet(Vec<Polygon>);
struct Polygon {
    points: Vec<Vec2>,
    rings: Vec<std::ops::Range<usize>>,
    caps: Vec<usize>,
}
fn signed_area(ring: &[Vec2]) -> f64 {
    let o = ring[0].as_dvec2();
    ring.iter()
        .zip(ring.iter().cycle().skip(1))
        .map(|(a, b)| (a.as_dvec2() - o).perp_dot(b.as_dvec2() - o))
        .sum::<f64>()
        * 0.5
}
impl PolygonSet {
    fn door_witnesses(&self, d: &DoorAperture) -> usize {
        let [left, right] = d.ends();
        let mut hits = 0;
        for p in &self.0 {
            for (i, ring) in p.rings.iter().enumerate() {
                let pts = &p.points[ring.clone()];
                let forward = (signed_area(pts) > 0.) == (i == 0);
                for (&a, &b) in pts.iter().zip(pts.iter().cycle().skip(1)) {
                    let (a, b) = if forward { (a, b) } else { (b, a) };
                    if (b - a).as_dvec2().dot(right - left) > 0.
                        && d.cut_on(a.as_dvec2(), b.as_dvec2()).is_some()
                    {
                        hits += 1;
                    }
                }
            }
        }
        hits
    }

    fn from_geo(
        shape: &FloorGeometry,
        origin: [f64; 2],
        shrink: f64,
        budget: &mut usize,
    ) -> Result<Self> {
        let polygons = match shape {
            FloorGeometry::Polygon(p) => std::slice::from_ref(p),
            FloorGeometry::MultiPolygon(p) => p.as_slice(),
        };
        ensure!(!polygons.is_empty(), "empty overlay polygon");
        let mut result = Vec::new();
        for polygon in polygons {
            let mut p = Polygon {
                points: Vec::new(),
                rings: Vec::new(),
                caps: Vec::new(),
            };
            for ring in polygon {
                ensure!(
                    ring.len() >= 4 && ring.first() == ring.last(),
                    "overlay ring must be closed"
                );
                *budget = budget
                    .checked_sub(ring.len())
                    .context("floor overlay exceeds point budget")?;
                let ring = &ring[..ring.len() - 1];
                let mean =
                    ring.iter().map(|p| DVec2::from_array(*p)).sum::<DVec2>() / ring.len() as f64;
                let start = p.points.len();
                for &coord in ring {
                    let v = xy(
                        (mean + (DVec2::from_array(coord) - mean) * shrink).to_array(),
                        origin,
                    )?
                    .as_vec2();
                    if p.points.len() == start || Some(&v) != p.points.last() {
                        p.points.push(v);
                    }
                }
                if p.points.len() > start + 1 && p.points[start] == *p.points.last().unwrap() {
                    p.points.pop();
                }
                let range = start..p.points.len();
                ensure!(
                    range.len() >= 3 && signed_area(&p.points[range.clone()]).abs() > 1e-6,
                    "degenerate overlay ring"
                );
                p.rings.push(range);
            }
            if p.rings.is_empty() {
                bail!("overlay polygon has no exterior ring");
            }
            let coords: Vec<f64> = p
                .points
                .iter()
                .flat_map(|v| [v.x as f64, v.y as f64])
                .collect();
            let holes: Vec<usize> = p.rings.iter().skip(1).map(|r| r.start).collect();
            p.caps = earcutr::earcut(&coords, &holes, 2)
                .context("cannot triangulate overlay polygon")?;
            ensure!(!p.caps.is_empty(), "overlay polygon has no surface");
            result.push(p);
        }
        Ok(Self(result))
    }
}

/// Paint order: alternate route, chosen casing, chosen line.
pub(crate) const ROUTE_PAINTS: usize = 3;
pub(crate) const ROUTE_RISE: f32 = 0.012;
const ROUTE_MARGIN_M: f64 = 64.; // Carrier only; shader decides width in screen pixels.
const MAX_ROUTE_POINTS: usize = 16_384;
const MAX_ROUTE_VERTICES: usize = 1_500_000;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct RouteVertex {
    pub position: [f32; 3],
    pub from: [f32; 3],
    pub to: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct RouteSegment {
    pub start: [f32; 3],
    pub end: [f32; 3],
}

pub(crate) struct RouteGeometry {
    pub vertices: [Vec<RouteVertex>; 2],
    pub inside: [Vec<RouteSegment>; 2],
    pub paint: RoutePaint,
    pub scope: [f64; 4],
    pub tiles: Vec<usize>,
}

pub(crate) struct RoutePaint {
    widths: [[f32; 2]; ROUTE_PAINTS],
    colors: [[[f32; 3]; ROUTE_PAINTS]; 2],
}

impl RoutePaint {
    fn new(style: Option<RouteStyle>) -> Result<Self> {
        let style = style.unwrap_or_default();
        let w = style.widths.unwrap_or_default();
        let widths = [w.alternative, w.casing, w.line];
        ensure!(
            widths.iter().flatten().all(|w| (0. ..=64.).contains(w)),
            "overlay route widths must be in [0, 64] pixels"
        );
        let colors = |p: RoutePalette| -> Result<_> {
            Ok([rgb(&p.alternative)?, rgb(&p.casing)?, rgb(&p.line)?])
        };
        Ok(Self {
            widths,
            colors: [colors(style.day)?, colors(style.night)?],
        })
    }
    pub fn values(&self, night: bool, zoom: f32, pixel_ratio: f32) -> [[f32; 4]; ROUTE_PAINTS] {
        let t = ((zoom - 14.) / 4.).clamp(0., 1.);
        std::array::from_fn(|i| {
            let [r, g, b] = self.colors[night as usize][i];
            let [a, z] = self.widths[i];
            [r, g, b, (a + (z - a) * t) * pixel_ratio * 0.5]
        })
    }
}

impl RouteGeometry {
    pub fn new(scene: &Scene, input: &RouteInput) -> Result<Option<Self>> {
        if input.routes.is_empty() {
            return Ok(None);
        }
        ensure!(
            input.chosen < input.routes.len() && input.routes.len() <= 32,
            "invalid chosen route or too many alternatives"
        );
        ensure!(
            input.routes.iter().map(Vec::len).sum::<usize>() <= MAX_ROUTE_POINTS,
            "route overlay exceeds point budget"
        );
        let paint = RoutePaint::new(input.style.clone())?;
        let mut vertices: [Vec<RouteVertex>; 2] = Default::default();
        let mut inside: [Vec<RouteSegment>; 2] = Default::default();
        let origin = scene.overlay_origin()?;
        let mut budget = MAX_ROUTE_VERTICES;
        let paths = input
            .routes
            .iter()
            .map(|line| {
                line.iter()
                    .cloned()
                    .map(|p| p.local(origin))
                    .collect::<Result<Vec<_>>>()
            })
            .collect::<Result<Vec<_>>>()?;
        let Some((lo, hi)) = paths
            .iter()
            .flatten()
            .map(|p| (p.0, p.0))
            .reduce(|(lo, hi), (p, _)| (lo.min(p), hi.max(p)))
        else {
            return Ok(None);
        };
        let scope = bounds(lo, hi, ROUTE_MARGIN_M);
        let tiles = scene.overlay_walk_tiles(scope);
        let terrain = scene.overlay_walk_surface(scope, &tiles);
        for (i, points) in paths.into_iter().enumerate() {
            let selected = (i == input.chosen) as usize;
            let dst = &mut vertices[selected];
            for pair in points.windows(2) {
                let ((a, alt_a), (b, alt_b)) = (pair[0], pair[1]);
                let length = (b - a).length();
                ensure!(
                    length <= 4_000.,
                    "route segment is outside the campus-scale scene"
                );
                if alt_a.is_some() || alt_b.is_some() {
                    let za = alt_a.or_else(|| terrain.height(a.to_array()).map(|v| v as f32));
                    let zb = alt_b.or_else(|| terrain.height(b.to_array()).map(|v| v as f32));
                    if let Some((za, zb)) = za.zip(zb) {
                        if length >= 1e-4 || (za - zb).abs() > 1e-4 {
                            // A vertical edge (lift) is valid even when XY is coincident.
                            inside[selected].push(RouteSegment {
                                start: [a.x as f32, a.y as f32, za + ROUTE_RISE],
                                end: [b.x as f32, b.y as f32, zb + ROUTE_RISE],
                            });
                        }
                    }
                    continue;
                }
                if length < 1e-4 {
                    continue;
                }
                let steps = (length / 24.).ceil() as usize;
                for s in 0..steps {
                    let a0 = a.lerp(b, s as f64 / steps as f64);
                    let b0 = a.lerp(b, (s + 1) as f64 / steps as f64);
                    // Split the line at actual triangle edges and layer intersections.
                    // All grades use the exact represented surfaces, including decks.
                    let pieces = drape(a0, b0, terrain.triangles_in(bounds(a0, b0, 0.001)));
                    for [from, to] in pieces {
                        let a = DVec2::new(from[0], from[1]);
                        let b = DVec2::new(to[0], to[1]);
                        let from = from.map(|v| v as f32);
                        let to = to.map(|v| v as f32);
                        for face in terrain.triangles_in(bounds(a, b, ROUTE_MARGIN_M)) {
                            let [p, q, r] = face.map(|v| DVec2::new(v[0], v[1]));
                            if (q - p).perp_dot(r - p).abs() < 1e-8 {
                                continue;
                            }
                            budget = budget
                                .checked_sub(3)
                                .context("route overlay exceeds terrain carrier budget")?;
                            dst.extend(face.map(|[x, y, z]| RouteVertex {
                                position: [x as f32, y as f32, z as f32 + ROUTE_RISE],
                                from,
                                to,
                            }));
                        }
                    }
                }
            }
        }
        Ok(Some(Self {
            vertices,
            inside,
            paint,
            scope,
            tiles,
        }))
    }
}

fn bounds(a: DVec2, b: DVec2, margin: f64) -> [f64; 4] {
    let lo = a.min(b) - margin;
    let hi = a.max(b) + margin;
    [lo.x, lo.y, hi.x, hi.y]
}

#[derive(Clone, Copy)]
struct Profile {
    start: f64,
    end: f64,
    height: f64,
    rise: f64,
}
impl Profile {
    fn from_face(a: DVec2, b: DVec2, triangle: [[f64; 3]; 3]) -> Option<Self> {
        let [p, q, r] = triangle.map(|v| DVec2::new(v[0], v[1]));
        let area = (q - p).perp_dot(r - p);
        if area.abs() < 1e-8 {
            return None;
        }
        let sign = area.signum();
        let mut lo: f64 = 0.;
        let mut hi: f64 = 1.;
        for (u, v) in [(p, q), (q, r), (r, p)] {
            let e = v - u;
            let k = e.perp_dot(a - u) * sign;
            let delta = e.perp_dot(b - a) * sign;
            if delta.abs() < 1e-10 {
                if k < -1e-8 {
                    return None;
                }
            } else {
                let t = -k / delta;
                if delta > 0. {
                    lo = lo.max(t);
                } else {
                    hi = hi.min(t);
                }
            }
            if hi - lo < 1e-8 {
                return None;
            }
        }
        let z = |point: DVec2| {
            let dp = point - p;
            let u = dp.perp_dot(r - p) / area;
            let v = (q - p).perp_dot(dp) / area;
            triangle[0][2] * (1. - u - v) + triangle[1][2] * u + triangle[2][2] * v
        };
        let height = z(a);
        Some(Self {
            start: lo,
            end: hi,
            height,
            rise: z(b) - height,
        })
    }
    fn z(self, t: f64) -> f64 {
        self.height + self.rise * t
    }
}

fn drape(a: DVec2, b: DVec2, faces: impl Iterator<Item = [[f64; 3]; 3]>) -> Vec<[[f64; 3]; 2]> {
    let profiles: Vec<_> = faces
        .filter_map(|face| Profile::from_face(a, b, face))
        .collect();
    let mut points = Vec::with_capacity(profiles.len() * 2);
    for (i, p) in profiles.iter().enumerate() {
        points.extend([p.start, p.end]);
        for q in &profiles[..i] {
            let slope = p.rise - q.rise;
            if slope.abs() > 1e-8 {
                let t = (q.height - p.height) / slope;
                if t > p.start.max(q.start) && t < p.end.min(q.end) {
                    points.push(t);
                }
            }
        }
    }
    points.sort_unstable_by(f64::total_cmp);
    points.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    let mut pieces: Vec<([f64; 2], Profile)> = Vec::new();
    for p in points.windows(2) {
        let (lo, hi) = (p[0], p[1]);
        let mid = (lo + hi) * 0.5;
        let Some(plane) = profiles
            .iter()
            .filter(|p| mid >= p.start && mid <= p.end)
            .max_by(|p, q| p.z(mid).total_cmp(&q.z(mid)))
            .copied()
        else {
            continue;
        };
        if let Some((range, last)) = pieces.last_mut() {
            if (range[1] - lo).abs() < 1e-9
                && (last.z(lo) - plane.z(lo)).abs() < 1e-5
                && (last.rise - plane.rise).abs() < 1e-5
            {
                range[1] = hi;
                continue;
            }
        }
        pieces.push(([lo, hi], plane));
    }
    pieces
        .into_iter()
        .map(|(r, p)| {
            r.map(|t| {
                let xy = a.lerp(b, t);
                [xy.x, xy.y, p.z(t)]
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::Terrain;

    #[test]
    fn projected_metres_match_the_browser_and_a_real_floor_keeps_both_voids() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/teaching4-overlay.json"))
                .unwrap();
        let floor: FloorInput = serde_json::from_value(fixture["floor"].clone()).unwrap();
        let origin = [681900., 3554700.];
        let [x, y] = xy([118.93, 32.11], origin).unwrap().to_array();
        assert!(
            (x - 195.929879141).abs() < 1e-4 && (y + 440.931937495).abs() < 1e-4,
            "{x}, {y}"
        );
        let mut points = MAX_FLOOR_POINTS;
        let geometry = PolygonSet::from_geo(&floor.plate, origin, 1., &mut points).unwrap();
        let p = &geometry.0[0];
        assert_eq!(p.rings.len(), 3);
        let cap_area = p
            .caps
            .chunks_exact(3)
            .map(|t| {
                (p.points[t[1]] - p.points[t[0]])
                    .as_dvec2()
                    .perp_dot((p.points[t[2]] - p.points[t[0]]).as_dvec2())
                    .abs()
                    * 0.5
            })
            .sum::<f64>();
        let expected = signed_area(&p.points[p.rings[0].clone()]).abs()
            - p.rings[1..]
                .iter()
                .map(|r| signed_area(&p.points[r.clone()]).abs())
                .sum::<f64>();
        assert!(
            expected > 0. && (cap_area - expected).abs() < 0.05,
            "{cap_area} vs {expected}"
        );
        let hole = xy(
            serde_json::from_value(fixture["holeProbe"].clone()).unwrap(),
            origin,
        )
        .unwrap()
        .as_vec2();
        assert!(!p
            .caps
            .chunks_exact(3)
            .any(|t| contains(hole, [p.points[t[0]], p.points[t[1]], p.points[t[2]]])));
    }
    fn contains(p: Vec2, [a, b, c]: [Vec2; 3]) -> bool {
        let sign = (b - a).perp_dot(c - a).signum();
        [(a, b), (b, c), (c, a)]
            .iter()
            .all(|&(x, y)| (y - x).perp_dot(p - x) * sign >= 0.)
    }

    #[test]
    fn route_breaks_exactly_at_terrain_edges_and_prefers_the_bridge_deck() {
        // Two grades meet at x=4. A distinct elevated deck overlays 6..8.
        let quad = |l, r, z0, z1| {
            let a = [l, -3., z0];
            let b = [r, -3., z1];
            let c = [r, 3., z1];
            let d = [l, 3., z0];
            [[a, b, c], [a, c, d]]
        };
        let ground = Terrain::from_triangles(
            [
                quad(0., 4., -9., -7.),
                quad(4., 10., -7., -10.),
                quad(6., 8., -5., -5.),
            ]
            .into_iter()
            .flatten(),
        );
        let a = DVec2::new(-1., 0.);
        let b = DVec2::new(11., 0.);
        let output = drape(a, b, ground.triangles_in(bounds(a, b, 0.001)));
        assert_eq!(output.len(), 4);
        let close = |a: [f64; 3], b: [f64; 3]| {
            assert!(
                a.into_iter().zip(b).all(|(v, w)| (v - w).abs() < 1e-9),
                "{a:?} vs {b:?}"
            )
        };
        close(output[0][0], [0., 0., -9.]);
        close(output[0][1], [4., 0., -7.]);
        close(output[2][0], [6., 0., -5.]);
        close(output[2][1], [8., 0., -5.]);
        close(output.last().unwrap()[1], [10., 0., -10.]);
        for [a, b] in output {
            let p = [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.];
            assert!((ground.height(p).unwrap() - (a[2] + b[2]) / 2.).abs() < 1e-9);
        }
    }

    #[test]
    #[ignore = "set TWIN_PACK_DIR to the terrain-enabled campus pack"]
    fn streamed_bridge_support_stays_above_the_eager_camera_water_plane() {
        let dir = std::path::PathBuf::from(std::env::var_os("TWIN_PACK_DIR").unwrap());
        let manifest: crate::scene::Manifest =
            serde_json::from_reader(std::fs::File::open(dir.join("manifest.json")).unwrap())
                .unwrap();
        let mut pack = std::fs::File::open(dir.join("twin.pack")).unwrap();
        let eager = manifest.eager.read(&mut pack).unwrap();
        let mut scene = Scene::from_manifest(manifest, &eager).unwrap();
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/teaching4-overlay.json"))
                .unwrap();
        let bridge: Vec<LngLat> = serde_json::from_value(fixture["bridge"].clone()).unwrap();
        let point = xy(bridge[3], scene.overlay_origin().unwrap())
            .unwrap()
            .to_array();
        let p = DVec2::from_array(point);
        let scope = bounds(p, p, 100.);
        let water = scene.terrain().height(point).unwrap();
        let before = scene.overlay_walk_surface(scope, &[]).height(point);
        assert!(
            before.is_none_or(|z| z < water),
            "{before:?} at water {water}"
        );
        scene
            .set_palette(&scene.manifest.palette.span.read(&mut pack).unwrap())
            .unwrap();
        for id in 0..scene.manifest.chunks.len() {
            let b = scene.manifest.chunks[id].bounds.map(f64::from);
            if b[0] <= scope[2] && b[2] >= scope[0] && b[1] <= scope[3] && b[3] >= scope[1] {
                let bytes = scene.manifest.chunks[id].span.read(&mut pack).unwrap();
                scene.add(id, &bytes).unwrap();
            }
        }
        let tiles = scene.overlay_walk_tiles(scope);
        let deck = scene
            .overlay_walk_surface(scope, &tiles)
            .height(point)
            .unwrap();
        assert!(
            deck >= water + 0.28,
            "route deck {deck} above eager water {water}"
        );
        assert!((deck - fixture["bridgeDeckHeightM"].as_f64().unwrap()).abs() < 0.03);
        assert_eq!(scene.terrain().height(point), Some(water));
        println!(
            "authored bridge node: eager={water:.6} m, deck={deck:.6} m, relevant tiles={tiles:?}"
        );
    }

    #[test]
    #[ignore = "needs the compiled door campus and its matching public model.json"]
    fn actual_door_rooms_have_visible_leaves_and_an_unobstructed_rendered_centre() {
        use serde_json::{json, Value};
        use std::{fs::File, path::PathBuf};
        let root = PathBuf::from(std::env::var_os("DOOR_TEST_CAMPUS").unwrap());
        let dir = root.join("twin");
        let manifest: crate::scene::Manifest =
            serde_json::from_reader(File::open(dir.join("manifest.json")).unwrap()).unwrap();
        let eager = manifest
            .eager
            .read(&mut File::open(dir.join(&manifest.pack)).unwrap())
            .unwrap();
        let scene = Scene::from_manifest(manifest, &eager).unwrap();
        let registry = scene.manifest.doors.as_ref().unwrap();
        let model: Value =
            serde_json::from_reader(File::open(root.join("model.json")).unwrap()).unwrap();
        let mut rooms_rendered = 0;
        for (floor_id, floor) in model["floors"].as_object().unwrap() {
            let doors: Vec<_> = registry
                .apertures
                .iter()
                .filter(|d| &d.floor == floor_id && d.room.is_some() && !d.closed)
                .collect();
            let Some(first) = doors.first() else { continue };
            let building = model["buildings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|b| b["id"] == first.building)
                .unwrap();
            let mut input = floor.clone();
            input["building"] = json!(first.building);
            input["heightM"] = building["height"].clone();
            input["levels"] = building["levels"].clone();
            for room in input["rooms"].as_array_mut().unwrap() {
                room["color"] = json!("#E3E5E8");
            }
            let overlay = FloorMesh::new(&scene, serde_json::from_value(input).unwrap()).unwrap();
            let plane = overlay.heights()[Part::Room as usize];
            assert!(
                (f64::from(plane[0]) - first.base_m).abs() < 0.002,
                "{floor_id}"
            );
            let leaf = rgb(&scene.manifest.materials[registry.materials.leaf].base_color).unwrap();
            for door in doors {
                let idx = overlay
                    .room_ids
                    .iter()
                    .position(|r| Some(r) == door.room.as_ref())
                    .unwrap() as u32;
                let [a, b] = door.ends().map(|p| p.as_vec2());
                let across = (b - a).normalize();
                let normal = Vec2::new(-across.y, across.x);
                let origin = (a + b) * 0.5 - normal * 0.14;
                let from = origin.extend(plane[0] + 1.1);
                let direction = normal.extend(0.0);
                let mut has_leaf = false;
                for (marks, owner) in overlay.vertices.chunks_exact(3).zip(&overlay.room) {
                    if *owner != Some(idx) {
                        continue;
                    }
                    has_leaf |= marks[0].color == leaf;
                    let to_xyz = |v: FloorVertex| {
                        Vec2::from_array(v.xy).extend(floor_vertex_z(plane, v.top))
                    };
                    let pa = to_xyz(marks[0]);
                    let e1 = to_xyz(marks[1]) - pa;
                    let e2 = to_xyz(marks[2]) - pa;
                    let h = direction.cross(e2);
                    let det = e1.dot(h);
                    if det.abs() <= 1e-6 {
                        continue;
                    }
                    let s = from - pa;
                    let q = s.cross(e1);
                    let (u, v, d) = (s.dot(h) / det, direction.dot(q) / det, e2.dot(q) / det);
                    assert!(
                        !(u >= 0. && v >= 0. && u + v <= 1. && d > 0. && d < 0.28),
                        "rendered wall obscures the portal {}",
                        door.id
                    );
                }
                assert!(has_leaf, "missing visible leaf geometry for {}", door.id);
                rooms_rendered += 1;
            }
        }
        assert!(rooms_rendered >= 1);
        eprintln!(
            "{rooms_rendered} same-source visible leaves and clear rendered room centre rays"
        );
    }

    #[test]
    fn route_input_keeps_walk_heights_and_underground_levels() {
        let route: RouteInput = serde_json::from_str(
            r#"{"chosen":0,"routes":[[
            [118.93,32.11], {"position":[118.93,32.11],"level":0,"heightM":70},
            {"position":[118.93,32.11],"level":-1,"heightM":-21.4},
            {"position":[118.93,32.11],"level":2,"heightM":-5.2,"building":"test/A"}
        ]]}"#,
        )
        .unwrap();
        let points = route
            .routes
            .into_iter()
            .next()
            .unwrap()
            .into_iter()
            .map(|p| p.local([0., 0.]).unwrap())
            .collect::<Vec<_>>();
        assert!(points.iter().all(|p| p.0 == points[0].0));
        assert_eq!(
            points.iter().map(|p| p.1).collect::<Vec<_>>(),
            [None, None, Some(-21.4), Some(-5.2)]
        );
    }

    #[test]
    fn route_styles_are_existing_colors_with_independent_interpolated_widths() {
        let p = RoutePaint::new(None).unwrap();
        let day = p.values(false, 14., 1.);
        let night = p.values(true, 18., 2.);
        assert_eq!(&day[2][..3], &rgb("#1F6FEB").unwrap());
        assert_eq!(&night[2][..3], &rgb("#5B9BFF").unwrap());
        assert_eq!([day[0][3], day[1][3], day[2][3]], [1.5, 2.5, 1.3]);
        assert_eq!([night[0][3], night[1][3], night[2][3]], [7., 11., 6.5]);
    }
}
