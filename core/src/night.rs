//! Procedural presentation lights derived from already delivered road surfaces.
use crate::scene::{Geometry, Manifest, Vertex};
use glam::{Vec2, Vec3};
use std::collections::{BTreeMap, HashMap};

const CELL: f32 = 2.0;
const SPACING: f32 = 34.0;
const MIN_SPACING: f32 = 23.0;
const FIELD_CELL: f32 = 4.0;
const POOL_RADIUS: f32 = 16.0;
const MAX_SIDE: u32 = 2048;
const MAX_LAMPS: usize = 512;
const ROAD_DOMAIN: f32 = 2300.0;
const LAMP_CODE: f32 = 24.0;

type Cell = (i32, i32);
const DIRS: [Cell; 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

fn grid(p: Vec2, step: f32) -> Cell {
    ((p.x / step).floor() as i32, (p.y / step).floor() as i32)
}

fn center(p: Cell, step: f32) -> Vec2 {
    (Vec2::new(p.0 as f32, p.1 as f32) + Vec2::splat(0.5)) * step
}

fn triangle_z(p: Vec2, tri: [Vec3; 3]) -> Option<f32> {
    let [a, b, c] = tri;
    let v = (b - a).truncate();
    let w = (c - a).truncate();
    let z = p - a.truncate();
    let denom = v.perp_dot(w);
    if denom.abs() < 0.0001 {
        return None;
    }
    let u = z.perp_dot(w) / denom;
    let v = v.perp_dot(z) / denom;
    (u >= -0.001 && v >= -0.001 && u + v <= 1.001).then(|| a.z + u * (b.z - a.z) + v * (c.z - a.z))
}

#[derive(Clone, Copy)]
struct Pole {
    ground: Vec3,
    // Horizontal direction toward the road.
    over_road: Vec2,
}

#[derive(Default)]
pub(crate) struct NightGround {
    pub(crate) mesh: Geometry,
    pub(crate) field: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) mapping: [f32; 4],
    pub(crate) count: usize,
}

impl NightGround {
    pub(crate) fn build(geometry: &Geometry, manifest: &Manifest) -> Self {
        let Some(road) = manifest
            .materials
            .iter()
            .position(|m| m.pattern.kind == "asphalt")
        else {
            return Self::empty();
        };
        let frame_material = manifest
            .materials
            .iter()
            .position(|m| m.pattern.kind == "metal" && m.metallic > 0.70)
            .unwrap_or(road) as u32;
        let mut cells = HashMap::<Cell, f32>::new();
        for ix in geometry.i.chunks_exact(3) {
            let vv = [ix[0], ix[1], ix[2]].map(|i| &geometry.v[i as usize]);
            if vv
                .iter()
                .any(|v| v.material != road as u32 || v.building != 0 || v.normal[2] < 0.6)
            {
                continue;
            }
            let tri = vv.map(|v| Vec3::from_array(v.position));
            let lo = tri[0].min(tri[1]).min(tri[2]).truncate();
            let hi = tri[0].max(tri[1]).max(tri[2]).truncate();
            // Eager ground is tiled. Ignore unreasonable or out-of-campus spans
            // rather than allocate memory proportional to arbitrary coordinates.
            if !lo.is_finite() || !hi.is_finite() || (hi - lo).max_element() > 365. {
                continue;
            }
            let (x0, y0) = grid(lo.max(Vec2::splat(-ROAD_DOMAIN)), CELL);
            let (x1, y1) = grid(hi.min(Vec2::splat(ROAD_DOMAIN)), CELL);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let cell = (x, y);
                    if let Some(z) = triangle_z(center(cell, CELL), tri) {
                        cells
                            .entry(cell)
                            .and_modify(|old| *old = old.max(z))
                            .or_insert(z);
                    }
                }
            }
        }
        let lamps = layout_poles(&cells);
        Self::finish(&lamps, frame_material)
    }

    fn empty() -> Self {
        Self {
            field: vec![0],
            width: 1,
            height: 1,
            ..Self::default()
        }
    }

    fn finish(lamps: &[Pole], material: u32) -> Self {
        if lamps.is_empty() {
            return Self::empty();
        }
        let patch = |pole: &Pole| pole.ground.truncate() + pole.over_road * 3.1;
        let (lo, hi) = lamps.iter().map(patch).fold(
            (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)),
            |(lo, hi), p| (lo.min(p), hi.max(p)),
        );
        let margin = Vec2::splat(POOL_RADIUS + FIELD_CELL);
        let lo = ((lo - margin) / FIELD_CELL).floor() * FIELD_CELL;
        let hi = ((hi + margin) / FIELD_CELL).ceil() * FIELD_CELL;
        let span = hi - lo;
        let width = (span.x / FIELD_CELL) as u32;
        let height = (span.y / FIELD_CELL) as u32;
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Self::empty();
        }
        let mut field = vec![0u8; (width * height) as usize];
        let mut mesh = Geometry::default();
        for pole in lamps {
            let p = patch(pole);
            let (x0, y0) = grid(p - margin - lo, FIELD_CELL);
            let (x1, y1) = grid(p + margin - lo, FIELD_CELL);
            for y in y0.max(0)..=y1.min(height as i32 - 1) {
                for x in x0.max(0)..=x1.min(width as i32 - 1) {
                    let q = center((x, y), FIELD_CELL) + lo - p;
                    let f = (1. - q.length_squared() / POOL_RADIUS.powi(2)).clamp(0., 1.);
                    let intensity = (f * f * 255.).round() as u8;
                    let idx = (y as u32 * width + x as u32) as usize;
                    field[idx] = field[idx].max(intensity);
                }
            }
            let foot = pole.ground;
            box_mesh(
                &mut mesh,
                material,
                0.,
                foot + Vec3::new(0., 0., 2.3),
                Vec3::new(0.055, 0.055, 2.3),
            );
            let arm = foot + (pole.over_road * 0.43).extend(4.52);
            box_mesh(
                &mut mesh,
                material,
                0.,
                arm,
                Vec3::new(0.065, 0.065, 0.065) + pole.over_road.abs().extend(0.) * 0.43,
            );
            let head = foot + (pole.over_road * 0.83).extend(4.52);
            box_mesh(
                &mut mesh,
                material,
                LAMP_CODE,
                head,
                Vec3::new(0.11, 0.11, 0.045) + pole.over_road.abs().extend(0.) * 0.19,
            );
        }
        Self {
            mesh,
            field,
            width,
            height,
            mapping: [lo.x, lo.y, span.x.recip(), span.y.recip()],
            count: lamps.len(),
        }
    }
}

fn layout_poles(road: &HashMap<Cell, f32>) -> Vec<Pole> {
    // At most one gate per square, only at a shoulder with road behind it.
    // Stable sorted anchors and tie-breaks make the same pack deterministic.
    let mut candidates: BTreeMap<Cell, (f32, Cell, Pole)> = BTreeMap::new();
    for (&at, &z) in road {
        let xy = center(at, CELL);
        let tile = grid(xy, SPACING);
        // Stagger the preferred location to avoid perfectly aligned rows.
        let dx = ((tile.0.wrapping_mul(11) ^ tile.1.wrapping_mul(7)) & 15) as f32 - 7.5;
        let score = (xy - center(tile, SPACING) - Vec2::new(dx, -dx * 0.71)).length_squared();
        for (dx, dy) in DIRS {
            if road.contains_key(&(at.0 + dx, at.1 + dy))
                || !road.contains_key(&(at.0 - dx, at.1 - dy))
                || road.contains_key(&(at.0 + dx * 2, at.1 + dy * 2))
            {
                continue;
            }
            let over_road = Vec2::new(-dx as f32, -dy as f32);
            let ground = (xy - over_road * 0.36).extend(z);
            let entry = (score, at, Pole { ground, over_road });
            candidates
                .entry(tile)
                .and_modify(|now| {
                    if (score, at) < (now.0, now.1) {
                        *now = entry;
                    }
                })
                .or_insert(entry);
            break;
        }
    }
    let mut lamps: Vec<Pole> = Vec::new();
    for (_, _, pole) in candidates.into_values() {
        if lamps.iter().all(|other| {
            (other.ground - pole.ground).truncate().length_squared() >= MIN_SPACING.powi(2)
        }) {
            lamps.push(pole);
            if lamps.len() >= MAX_LAMPS {
                break;
            }
        }
    }
    lamps
}

fn box_mesh(mesh: &mut Geometry, material: u32, light: f32, c: Vec3, h: Vec3) {
    let p = c - h;
    let q = c + h;
    let [a, b, c, d, e, f, g, h] = [
        [p.x, p.y, p.z],
        [q.x, p.y, p.z],
        [q.x, q.y, p.z],
        [p.x, q.y, p.z],
        [p.x, p.y, q.z],
        [q.x, p.y, q.z],
        [q.x, q.y, q.z],
        [p.x, q.y, q.z],
    ];
    for (normal, points) in [
        (Vec3::NEG_Z, [d, c, b, a]),
        (Vec3::Z, [e, f, g, h]),
        (Vec3::NEG_X, [d, a, e, h]),
        (Vec3::X, [b, c, g, f]),
        (Vec3::NEG_Y, [a, b, f, e]),
        (Vec3::Y, [c, d, h, g]),
    ] {
        let i = mesh.v.len() as u32;
        for pos in points {
            mesh.v.push(Vertex {
                position: pos,
                normal: normal.to_array(),
                uv: [0.; 2],
                ao: 1.,
                material,
                light,
                building: 0,
            });
        }
        mesh.i.extend([i, i + 1, i + 2, i, i + 2, i + 3]);
    }
    mesh.bounds = Some(
        mesh.bounds
            .map_or((p, q), |(lo, hi)| (lo.min(p), hi.max(q))),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_road_shoulders_respect_actual_grade_and_spacing() {
        let pavement = (-28..=40)
            .flat_map(|x| (-1..=1).map(move |y| ((x, y), x as f32 * 0.01 - 13.)))
            .collect();
        let lamps = layout_poles(&pavement);
        assert!(lamps.len() >= 3);
        for (i, pole) in lamps.iter().enumerate() {
            let p = pole.ground.truncate();
            assert_eq!(pavement[&grid(p, CELL)], pole.ground.z);
            assert!(lamps[..i]
                .iter()
                .all(|q| (q.ground.truncate() - p).length() >= MIN_SPACING));
        }
        let rendered = NightGround::finish(&lamps, 0);
        assert_eq!(lamps.len(), rendered.count);
        assert!(rendered.field.iter().any(|i| *i > 200));
        assert!(rendered.mesh.v.iter().any(|v| v.light == LAMP_CODE));
    }
}
