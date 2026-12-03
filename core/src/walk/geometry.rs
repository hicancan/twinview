//! Horizontal footprint predicates and swept-disc wall contact.
use crate::doors::DoorAperture;
use anyhow::{ensure, Result};
use glam::DVec2;
use serde::{Deserialize, Serialize};

const EPS: f64 = 1e-8;
const SKIN: f64 = 0.001;

/// Local metre rings. The first ring is the exterior; subsequent rings are holes.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(transparent)]
pub struct WalkPolygon(pub Vec<Vec<[f64; 2]>>);

#[derive(Clone, Copy)]
struct Bounds {
    low: DVec2,
    high: DVec2,
}
impl Bounds {
    fn from(a: DVec2, b: DVec2) -> Self {
        Self {
            low: a.min(b),
            high: a.max(b),
        }
    }
    fn expand(self, r: f64) -> Self {
        Self {
            low: self.low - r,
            high: self.high + r,
        }
    }
    fn sees(self, other: Self) -> bool {
        self.low.cmple(other.high).all() && other.low.cmple(self.high).all()
    }
}

#[derive(Clone, Copy)]
struct Edge {
    a: DVec2,
    b: DVec2,
    tangent: DVec2,
    len: f64,
    bounds: Bounds,
}
impl Edge {
    fn new(a: DVec2, b: DVec2) -> Option<Self> {
        let v = b - a;
        let len = v.length();
        (len > EPS).then(|| Self {
            a,
            b,
            tangent: v / len,
            len,
            bounds: Bounds::from(a, b),
        })
    }
    fn distance_sq(self, p: DVec2) -> f64 {
        let t = (p - self.a).dot(self.tangent).clamp(0., self.len);
        p.distance_squared(self.a + self.tangent * t)
    }
    fn hit(self, p: DVec2, delta: DVec2, radius: f64) -> Option<(f64, DVec2)> {
        let span = Bounds::from(p, p + delta).expand(radius);
        if !span.sees(self.bounds) {
            return None;
        }
        let mut nearest = None;
        let mut save = |t: f64, normal: DVec2| {
            if (-EPS..=1.).contains(&t)
                && delta.dot(normal) < -EPS
                && nearest.is_none_or(|(best, _)| t < best)
            {
                nearest = Some((t.max(0.), normal));
            }
        };
        let normal = self.tangent.perp();
        let relative = p - self.a;
        let normal_velocity = delta.dot(normal);
        if normal_velocity.abs() > EPS {
            for sign in [-1., 1.] {
                let t = (sign * radius - relative.dot(normal)) / normal_velocity;
                let lateral = (relative + delta * t).dot(self.tangent);
                if (-EPS..=self.len + EPS).contains(&lateral) {
                    save(t, sign * normal);
                }
            }
        }
        let speed_sq = delta.length_squared();
        if speed_sq > EPS * EPS {
            for end in [self.a, self.b] {
                let relative = p - end;
                let project = relative.dot(delta);
                let c = relative.length_squared() - radius * radius;
                let discr = project * project - speed_sq * c;
                if discr >= 0. {
                    let t = (-project - discr.sqrt()) / speed_sq;
                    save(t, (relative + delta * t).normalize_or_zero());
                }
            }
        }
        nearest
    }
}

#[derive(Clone)]
pub(crate) struct Polygon {
    bounds: Bounds,
    rings: Vec<Vec<Edge>>,
}
impl Polygon {
    pub fn new(shape: WalkPolygon) -> Result<Self> {
        ensure!(
            !shape.0.is_empty() && shape.0.len() <= 1024,
            "invalid walking polygon"
        );
        let mut rings = Vec::with_capacity(shape.0.len());
        let mut bound = None;
        for ring in shape.0 {
            ensure!(
                (3..=16_384).contains(&ring.len()),
                "invalid walking ring length"
            );
            let points: Vec<_> = ring.into_iter().map(DVec2::from_array).collect();
            ensure!(
                points
                    .iter()
                    .all(|v| v.is_finite() && v.abs().max_element() <= 100_000.),
                "walking polygon must use finite local metres"
            );
            let p0 = points[0];
            let area = points
                .iter()
                .copied()
                .zip(points.iter().copied().cycle().skip(1))
                .map(|(a, b)| (a - p0).perp_dot(b - p0))
                .sum::<f64>();
            ensure!(area.abs() > 1e-6, "empty walking ring");
            if bound.is_none() {
                bound = Some(
                    points
                        .iter()
                        .copied()
                        .fold(Bounds { low: p0, high: p0 }, |b, p| Bounds {
                            low: b.low.min(p),
                            high: b.high.max(p),
                        }),
                );
            }
            rings.push(
                points
                    .iter()
                    .copied()
                    .zip(points.iter().copied().cycle().skip(1))
                    .filter_map(|(a, b)| Edge::new(a, b))
                    .collect(),
            );
        }
        Ok(Self {
            bounds: bound.unwrap(),
            rings,
        })
    }
    fn ring_contains(ring: &[Edge], p: DVec2) -> bool {
        let mut inside = false;
        for edge in ring {
            let (a, b) = (edge.a, edge.b);
            if edge.distance_sq(p) <= EPS * EPS {
                return true;
            }
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (b.x - a.x) * (p.y - a.y) / (b.y - a.y) {
                inside = !inside;
            }
        }
        inside
    }
    pub fn contains(&self, p: DVec2) -> bool {
        self.bounds.sees(Bounds::from(p, p))
            && Self::ring_contains(&self.rings[0], p)
            && !self.rings[1..].iter().any(|r| Self::ring_contains(r, p))
    }
    pub fn gap(&self, p: DVec2) -> f64 {
        if self.contains(p) {
            0.
        } else {
            self.border_sq(p).sqrt()
        }
    }
    fn border_sq(&self, p: DVec2) -> f64 {
        self.rings
            .iter()
            .flatten()
            .map(|e| e.distance_sq(p))
            .fold(f64::INFINITY, f64::min)
    }
    pub fn center_hint(&self) -> DVec2 {
        (self.bounds.low + self.bounds.high) * 0.5
    }
    pub fn edge_count(&self) -> usize {
        self.rings.iter().map(Vec::len).sum()
    }
}

pub(crate) struct Region {
    allowed: Option<Vec<Polygon>>,
    solids: Vec<Polygon>,
    barriers: Vec<Edge>,
}
impl Region {
    pub fn new(allowed: Option<Vec<WalkPolygon>>, solids: Vec<WalkPolygon>) -> Result<Self> {
        Self::with_barriers(allowed, solids, Vec::new())
    }
    pub fn with_barriers(
        allowed: Option<Vec<WalkPolygon>>,
        solids: Vec<WalkPolygon>,
        barriers: Vec<[DVec2; 2]>,
    ) -> Result<Self> {
        ensure!(barriers.len() <= 150_000, "walking wall budget exceeded");
        let barriers = barriers
            .into_iter()
            .map(|[a, b]| {
                ensure!(
                    a.abs().cmple(DVec2::splat(100_000.)).all()
                        && b.abs().cmple(DVec2::splat(100_000.)).all(),
                    "invalid local walking wall"
                );
                Edge::new(a, b).ok_or_else(|| anyhow::anyhow!("zero-length walking wall"))
            })
            .collect::<Result<Vec<_>>>()?;
        let parse = |src: Vec<WalkPolygon>| {
            src.into_iter()
                .map(Polygon::new)
                .collect::<Result<Vec<_>>>()
        };
        let allowed = allowed.map(parse).transpose()?;
        let solids = parse(solids)?;
        ensure!(
            allowed
                .iter()
                .flatten()
                .chain(&solids)
                .map(Polygon::edge_count)
                .sum::<usize>()
                .saturating_add(barriers.len())
                <= 150_000,
            "walking boundary budget exceeded"
        );
        Ok(Self {
            allowed,
            solids,
            barriers,
        })
    }
    pub fn clear(&self, p: DVec2, radius: f64) -> bool {
        self.clear_except(p, radius, None)
    }

    fn clear_except(&self, p: DVec2, radius: f64, except: Option<usize>) -> bool {
        let pad = (radius - EPS).max(0.);
        let r2 = pad * pad;
        let bounds = Bounds::from(p, p).expand(radius);
        self.allowed.as_ref().is_none_or(|polys| {
            polys
                .iter()
                .any(|poly| poly.contains(p) && poly.border_sq(p) >= r2)
        }) && self
            .solids
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != except)
            .all(|(_, poly)| {
                !poly.bounds.sees(bounds) || (!poly.contains(p) && poly.border_sq(p) >= r2)
            })
            && self
                .barriers
                .iter()
                .all(|edge| !edge.bounds.sees(bounds) || edge.distance_sq(p) >= r2.max(EPS * EPS))
    }

    // A witnessed stair may leave its own geometric core, but not cut
    // through another room, a plate rim/hole, or any neighbouring core.
    pub fn clear_stair_exit(&self, portal: DVec2, stance: DVec2, radius: f64, core: usize) -> bool {
        let span = Bounds::from(portal, stance).expand(radius);
        self.clear_except(portal, radius, Some(core))
            && self.clear(stance, radius)
            && !self
                .allowed
                .iter()
                .flatten()
                .chain(
                    self.solids
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| *i != core)
                        .map(|(_, p)| p),
                )
                .filter(|p| p.bounds.sees(span))
                .flat_map(|p| p.rings.iter().flatten())
                .chain(self.barriers.iter().filter(|edge| edge.bounds.sees(span)))
                .any(|edge| edge.hit(portal, stance - portal, radius).is_some())
    }

    fn owns_door(shape: &Polygon, ends: [DVec2; 2], reveal: bool) -> bool {
        let [a, b] = ends;
        let middle = (a + b) * 0.5;
        let normal = (b - a).normalize().perp();
        if reveal {
            return shape.border_sq(middle) <= 0.016_f64.powi(2)
                && shape.contains(middle + normal * 0.45)
                && !shape.contains(middle - normal * 0.45);
        }
        let inward = normal * 0.002;
        shape.contains(middle + inward)
            && !shape.contains(middle - inward)
            && shape
                .rings
                .iter()
                .flatten()
                .filter(|wall| DoorAperture::cut_edge(ends, wall.a, wall.b).is_some())
                .count()
                == 1
    }

    pub(super) fn portal_solid(
        &self,
        range: std::ops::Range<usize>,
        span: [DVec2; 2],
        revealed: bool,
    ) -> Option<usize> {
        let mut owners = range.filter(|&i| Self::owns_door(&self.solids[i], span, revealed));
        let owner = owners.next()?;
        owners.next().is_none().then_some(owner)
    }

    /// Prove a full swept disc against the floor rim and solid walls,
    /// replacing only the one registered boundary segment by its two jambs.
    pub(super) fn portal_sweep(
        &self,
        owner: Option<usize>,
        span: [DVec2; 2],
        revealed: bool,
        outside: DVec2,
        inside: DVec2,
        radius: f64,
    ) -> bool {
        let movement = inside - outside;
        let swept = Bounds::from(outside, inside).expand(radius);
        let r2 = (radius - EPS).max(0.).powi(2);
        let hits = |wall: Edge| {
            wall.distance_sq(outside) < r2
                || wall.distance_sq(inside) < r2
                || wall.hit(outside, movement, radius).is_some()
        };
        let test = |wall: &Edge, cut: bool| {
            if cut {
                let opening = if revealed {
                    Self::reveal_cut(span, *wall)
                } else {
                    DoorAperture::cut_edge(span, wall.a, wall.b)
                };
                if let Some([lo, hi]) = opening {
                    return [
                        Edge::new(wall.a, wall.a + wall.tangent * lo),
                        Edge::new(wall.a + wall.tangent * hi, wall.b),
                    ]
                    .into_iter()
                    .flatten()
                    .all(|edge| !hits(edge));
                }
            }
            !hits(*wall)
        };
        if let Some(allowed) = &self.allowed {
            let mut witnesses = allowed
                .iter()
                .enumerate()
                .filter(|(_, p)| Self::owns_door(p, span, revealed));
            let Some((opening, plate)) = witnesses.next() else {
                return false;
            };
            if witnesses.next().is_some()
                || !plate.contains(inside)
                || plate.contains(outside)
                || allowed
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.bounds.sees(swept))
                    .any(|(i, p)| !p.rings.iter().flatten().all(|e| test(e, i == opening)))
            {
                return false;
            }
        }
        self.solids
            .iter()
            .enumerate()
            .filter(|(_, p)| p.bounds.sees(swept))
            .all(|(i, p)| {
                let known = Some(i) == owner;
                (known || (!p.contains(outside) && !p.contains(inside)))
                    && p.rings.iter().flatten().all(|e| test(e, known))
            })
            && self
                .barriers
                .iter()
                .filter(|e| e.bounds.sees(swept))
                .all(|e| !hits(*e))
    }

    /// A near-corner model rim can enter the approved doorway lane on
    /// more than one adjacent edge. Clip those segments only inside the
    /// true opening width and a 15cm threshold band, never a whole wall.
    fn reveal_cut(span: [DVec2; 2], wall: Edge) -> Option<[f64; 2]> {
        let [a, b] = span;
        let length = a.distance(b);
        let across = (b - a) / length;
        let normal = across.perp();
        let mut lo = 0.;
        let mut hi = wall.len;
        for (axis, bounds) in [(across, [0., length]), (normal, [-0.15, 0.15])] {
            let at = (wall.a - a).dot(axis);
            let slope = wall.tangent.dot(axis);
            if slope.abs() < EPS {
                if !(bounds[0]..=bounds[1]).contains(&at) {
                    return None;
                }
            } else {
                let u = (bounds[0] - at) / slope;
                let v = (bounds[1] - at) / slope;
                lo = f64::max(lo, u.min(v));
                hi = f64::min(hi, u.max(v));
            }
        }
        (hi - lo > EPS).then_some([lo, hi])
    }

    pub fn rim_gap(&self, p: DVec2) -> f64 {
        self.allowed
            .iter()
            .flatten()
            .map(|shape| shape.border_sq(p))
            .fold(f64::INFINITY, f64::min)
            .sqrt()
    }
    // No boundary crossing, even if both endpoints are on clear terrain.
    // This tests the guide's mathematical centreline, not a moving body.
    pub fn clear_origin_line(&self, start: DVec2, end: DVec2) -> bool {
        let span = Bounds::from(start, end);
        self.clear(start, 0.)
            && self.clear(end, 0.)
            && !self
                .allowed
                .iter()
                .flatten()
                .chain(&self.solids)
                .filter(|shape| shape.bounds.sees(span))
                .flat_map(|shape| shape.rings.iter().flatten())
                .chain(self.barriers.iter().filter(|edge| edge.bounds.sees(span)))
                .any(|edge| edge.hit(start, end - start, 0.).is_some())
    }

    pub fn clamp_contact(&self, start: DVec2, motion: DVec2, radius: f64) -> DVec2 {
        let mut p = start;
        let mut remaining = motion;
        for _ in 0..4 {
            let distance = remaining.length();
            if distance <= EPS {
                break;
            }
            let bounds = Bounds::from(p, p + remaining).expand(radius);
            let hit = self
                .allowed
                .iter()
                .flatten()
                .chain(&self.solids)
                .filter(|shape| shape.bounds.sees(bounds))
                .flat_map(|shape| shape.rings.iter().flatten())
                .chain(self.barriers.iter().filter(|edge| edge.bounds.sees(bounds)))
                .filter_map(|edge| edge.hit(p, remaining, radius))
                .min_by(|(a, _), (b, _)| a.total_cmp(b));
            let Some((t, normal)) = hit else {
                let end = p + remaining;
                if self.clear(end, radius) {
                    p = end;
                }
                break;
            };
            let advance = (t - SKIN / distance).max(0.);
            p += remaining * advance;
            remaining *= 1. - advance;
            remaining -= remaining.dot(normal).min(0.) * normal;
        }
        p
    }
}

#[cfg(test)]
mod stair_exit_tests {
    use super::*;
    fn r(a: [f64; 2], b: [f64; 2]) -> WalkPolygon {
        WalkPolygon(vec![vec![a, [b[0], a[1]], b, [a[0], b[1]]]])
    }
    #[test]
    fn a_swept_stair_exit_can_ignore_only_the_identified_core() {
        let plate = Some(vec![r([-3., -3.], [3., 3.])]);
        let core = r([-1., -1.], [0., 1.]);
        let start = DVec2::ZERO;
        let end = DVec2::new(1., 0.);
        let clear = Region::new(plate.clone(), vec![core.clone()]).unwrap();
        assert!(clear.clear(end, 0.24) && clear.clear_stair_exit(start, end, 0.24, 0));
        let wall = r([0.45, -0.25], [0.55, 0.25]);
        let covered = Region::new(plate.clone(), vec![core.clone(), wall]).unwrap();
        assert!(covered.clear(end, 0.24) && !covered.clear_stair_exit(start, end, 0.24, 0));
        assert!(!covered.clear_stair_exit(start, end, 0.24, 1));
    }
}

#[cfg(test)]
mod door_barrier_tests {
    use super::*;

    #[test]
    fn the_same_wall_blocks_stance_manual_sweep_and_stair_exit() {
        let a = DVec2::new(-0.5, 0.);
        let b = DVec2::new(0.5, 0.);
        let region = Region::with_barriers(None, vec![], vec![[a, b]]).unwrap();
        let p = DVec2::new(0., -0.061);
        assert!(
            !region.clear(p, 0.24),
            "an avatar cannot start inside the open room's remaining wall"
        );
        let p = DVec2::new(0., -0.4);
        let q = DVec2::new(0., 0.4);
        assert!(region.clear(p, 0.24) && region.clear(q, 0.24));
        assert!(!region.clear_origin_line(p, q));
        assert!(!region.clear_stair_exit(p, q, 0.24, 7));
        assert!(region.clamp_contact(p, q - p, 0.24).y <= -0.24);
    }
}
