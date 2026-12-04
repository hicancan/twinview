//! Exact dry support along projected lines. A continuous plane uses its
//! directional slope, not a height allowance that accumulates every frame.
use super::{Terrain, Triangle};
use glam::{DVec2, DVec3};

const XY_EPS: f64 = 0.00000012;
const Z_EPS: f64 = 0.00002;
const BAND_M: f64 = 0.35;
const STEP_FLOAT_EPS: f64 = 0.0000001;
const MAX_TRACE_FACES: usize = 96;
const MAX_STRIP_FACES: usize = 32;
const PACK_SEAM_WIDTH_M: f64 = 0.001;
const PACK_SEAM_DEPTH_M: f64 = 0.008;
const PACK_SLIVER_WIDTH_M: f64 = 0.00025;
const PACK_SLIVER_RISE_M: f64 = 0.060;

#[derive(Clone, Copy)]
pub(crate) struct StepEdge {
    pub point: DVec2,
    pub forward: DVec2,
    pub rise: f64,
}

#[derive(Clone, Copy)]
pub(crate) struct WalkTrace {
    pub start_z: f64,
    pub end_z: f64,
    pub step: Option<StepEdge>,
}

#[derive(Clone, Copy)]
struct Span {
    begin: f64,
    end: f64,
    entry: Option<DVec2>,
    exit: Option<DVec2>,
    plane: [f64; 2],
    group: u32,
    face: usize,
    gradient: f64,
}
impl Span {
    fn z(self, s: f64) -> f64 {
        self.plane[0] + self.plane[1] * s
    }
    fn slope(self) -> f64 {
        self.plane[1]
    }
}

fn project(face: &Triangle, origin: DVec2, dir: DVec2, length: f64) -> Option<Span> {
    let [a, b, c] = face.vertices.map(|p| DVec3::from_array(p.map(f64::from)));
    let p = (b - a).truncate();
    let q = (c - a).truncate();
    let area = p.perp_dot(q);
    if area.abs() < 1e-8 {
        return None;
    }
    let gb = -q.perp() / area;
    let gc = p.perp() / area;
    let gradients = [-(gb + gc), gb, gc];
    let relative = origin - a.truncate();
    let u = gb.dot(relative);
    let v = gc.dot(relative);
    let weights = [1. - u - v, u, v];
    let gradient = gb * (b.z - a.z) + gc * (c.z - a.z);
    let mut span = Span {
        begin: 0.,
        end: length,
        entry: None,
        exit: None,
        plane: [a.z + u * (b.z - a.z) + v * (c.z - a.z), gradient.dot(dir)],
        gradient: gradient.length(),
        group: face.support_group,
        face: 0,
    };
    for (grad, weight) in gradients.into_iter().zip(weights) {
        let drift = grad.dot(dir);
        let norm = grad.length();
        if drift.abs() <= norm * 1e-12 {
            if weight < -norm * XY_EPS {
                return None;
            }
            continue;
        }
        let s = -weight / drift;
        if drift > 0. && s >= span.begin - XY_EPS {
            span.begin = span.begin.max(s);
            span.entry = Some(grad / norm);
        } else if drift < 0. && s <= span.end + XY_EPS {
            span.end = span.end.min(s);
            span.exit = Some(-grad / norm);
        }
    }
    if span.begin > span.end + XY_EPS {
        return None;
    }
    span.begin = span.begin.clamp(0., length);
    span.end = span.end.clamp(span.begin, length);
    Some(span)
}

fn top(spans: impl Iterator<Item = Span>, s: f64, inward: f64) -> Option<Span> {
    spans.max_by(|a, b| {
        a.z(s)
            .total_cmp(&b.z(s))
            .then_with(|| (a.slope() * inward).total_cmp(&(b.slope() * inward)))
    })
}

impl Terrain {
    /// A line is covered by real dry faces, with at most one genuine abrupt
    /// rise/drop. Final motion still uses both body clearance and a larger
    /// two-sided landing witness. No height change is permitted just because
    /// enough small iterative moves could climb the same continuous plane.
    pub(crate) fn walk_trace(
        &self,
        from: DVec2,
        to: DVec2,
        reference_z: f64,
        grade: f64,
        max_step: f64,
    ) -> Option<WalkTrace> {
        let displacement = to - from;
        let length = displacement.length();
        if length <= XY_EPS {
            return None;
        }
        let direction = displacement / length;
        let l = from.min(to) - DVec2::splat(XY_EPS);
        let u = from.max(to) + DVec2::splat(XY_EPS);
        let mut spans = Vec::with_capacity(8);
        for face in self.faces_in([l.x, l.y, u.x, u.y]) {
            let Some(mut span) = project(face, from, direction, length) else {
                continue;
            };
            let lo = span.z(span.begin).min(span.z(span.end));
            let hi = span.z(span.begin).max(span.z(span.end));
            let band = [reference_z - BAND_M, reference_z + BAND_M];
            if hi < band[0] - Z_EPS || lo > band[1] + Z_EPS {
                continue;
            }
            // Do not turn a numerical vertical-band cutoff into a ledge.
            if lo < band[0] - Z_EPS || hi > band[1] + Z_EPS || spans.len() >= MAX_TRACE_FACES {
                return None;
            }
            span.face = spans.len();
            spans.push(span);
        }
        let begin = top(spans.iter().copied().filter(|f| f.begin <= XY_EPS), 0., 1.)?;
        let end = top(
            spans.iter().copied().filter(|f| f.end >= length - XY_EPS),
            length,
            -1.,
        )?;
        let start_z = begin.z(0.);
        let end_z = end.z(length);
        let mut events = Vec::with_capacity(spans.len() * 2 + 2);
        events.extend([0., length]);
        events.extend(spans.iter().flat_map(|f| [f.begin, f.end]));
        events.sort_unstable_by(f64::total_cmp);
        events.dedup_by(|a, b| (*a - *b).abs() <= XY_EPS);
        let mut jumps = [None, None];
        let mut count = 0;
        let mut transition = |last: Span, next: Span, s: f64| {
            let rise = next.z(s) - last.z(s);
            if rise.abs() <= Z_EPS {
                return Some(());
            }
            if count == jumps.len()
                || rise.abs() > max_step + STEP_FLOAT_EPS
                || last.group == 0
                || next.group == 0
                || last.gradient > grade + 1e-7
                || next.gradient > grade + 1e-7
            {
                return None;
            }
            let forward = if rise > 0. && (next.begin - s).abs() <= XY_EPS {
                next.entry
            } else if rise < 0. && (last.end - s).abs() <= XY_EPS {
                last.exit
            } else {
                None
            }?;
            (forward.dot(direction) > 1e-5).then_some(())?;
            jumps[count] = Some((
                StepEdge {
                    point: from + direction * s,
                    forward,
                    rise,
                },
                last,
                next,
                s,
            ));
            count += 1;
            Some(())
        };
        let mut prev = begin;
        for win in events.windows(2) {
            let [a, b] = [win[0], win[1]];
            let mid = (a + b) * 0.5;
            let active = || {
                spans
                    .iter()
                    .copied()
                    .filter(move |p| p.begin <= mid && mid <= p.end)
            };
            let first = top(active(), a, 1.)?;
            let last = top(active(), b, -1.)?;
            // On an interval with no face boundary the top envelope is
            // convex. Interior directional derivatives lie between the
            // derivatives at its two ends, even if two faces intersect.
            if first.slope().abs() > grade + 1e-7 || last.slope().abs() > grade + 1e-7 {
                return None;
            }
            transition(prev, first, a)?;
            prev = last;
        }
        transition(prev, end, length)?;
        let step = match jumps {
            [None, None] => None,
            [Some((edge, _, _, _)), None] => Some(edge),
            [Some((down, before, _, _)), Some((up, _, after, _))]
                if !self.physical_support
                    && before.group == after.group
                    && down.rise < 0.
                    && up.rise > 0.
                    && down.rise.abs() <= PACK_SEAM_DEPTH_M
                    && up.rise <= PACK_SEAM_DEPTH_M
                    && down.point.distance(up.point) <= PACK_SEAM_WIDTH_M =>
            {
                // The same upper mesh resumes across a sub-millimetre
                // continuously backed triangle seam. No missing support
                // and no change to either direction's continuous grade.
                None
            }
            [Some((up, before, raised, s0)), Some((down, _, after, s1))]
                if !self.physical_support
                    && up.rise > 0.
                    && down.rise < 0.
                    && up.rise <= PACK_SLIVER_RISE_M
                    && down.rise.abs() <= PACK_SLIVER_RISE_M
                    && s1 - s0 <= PACK_SLIVER_WIDTH_M
                    && before.group == raised.group
                    && before.face == after.face
                    && before.begin <= s0
                    && before.end >= s1 =>
            {
                // Both ends use the identical lower face, which covers the
                // entire overprint from its own mesh. A submillimetre apex
                // isn't a landing on which to stop; avoid promoting it to
                // a stand or blocking the ordinary continuously backed leg.
                None
            }
            _ => return None,
        };
        Some(WalkTrace {
            start_z,
            end_z,
            step,
        })
    }

    /// Prove the treads on either side of a curb across the swept footprint
    /// strip, not merely at two endpoint probes. Triangle vertices and
    /// pairwise edge crossings partition the lateral axis into constant
    /// support arrangements; no unresolved slit/hole is accepted.
    pub(crate) fn tread_strip(
        &self,
        edge: StepEdge,
        depth: f64,
        radius: f64,
        reference_z: f64,
        grade: f64,
        max_step: f64,
    ) -> bool {
        self.strip_lanes(
            edge.point,
            edge.forward,
            depth,
            radius,
            reference_z,
            |a, b| {
                self.walk_trace(a, b, reference_z, grade, max_step)
                    .and_then(|o| o.step)
                    .is_some_and(|s| {
                        s.rise.signum() == edge.rise.signum()
                            && (s.rise - edge.rise).abs() < 0.04
                            && (s.point - (a + b) * 0.5).dot(edge.forward).abs() < depth * 0.34
                    })
            },
        )
    }

    pub(crate) fn dry_door_approach(
        &self,
        from: DVec2,
        at: DVec2,
        radius: f64,
        z: f64,
        grade: f64,
        max_step: f64,
    ) -> bool {
        let d = from.distance(at);
        d > 0.
            && self.strip_lanes(
                (from + at) * 0.5,
                (at - from) / d,
                d * 0.5,
                radius,
                z,
                |a, b| {
                    self.walk_trace(a, b, z, grade, max_step)
                        .is_some_and(|track| (track.end_z - z).abs() <= max_step)
                },
            )
    }

    fn strip_lanes(
        &self,
        middle: DVec2,
        n: DVec2,
        depth: f64,
        radius: f64,
        reference_z: f64,
        supported: impl Fn(DVec2, DVec2) -> bool,
    ) -> bool {
        let t = n.perp();
        let r = radius.max(0.01);
        let half = n.abs() * depth + t.abs() * r;
        let a = middle - half;
        let b = middle + half;
        let mut corners = Vec::with_capacity(64);
        let mut lines = Vec::with_capacity(64);
        let mut selected = 0;
        for face in self.faces_in([a.x, a.y, b.x, b.y]) {
            // A non-ground overlay within the vertical band cannot be used
            // as a landing (nor masked by a lower floor passing beneath it).
            let sample_mid = DVec3::new(middle.x, middle.y, reference_z);
            if face.bounds.max.z < reference_z - BAND_M || face.bounds.min.z > reference_z + BAND_M
            {
                continue;
            }
            let pts = face.vertices.map(|p| {
                let q = DVec3::from_array(p.map(f64::from)) - sample_mid;
                DVec2::new(q.truncate().dot(n), q.truncate().dot(t))
            });
            if pts.iter().all(|q| q.x < -depth)
                || pts.iter().all(|q| q.x > depth)
                || pts.iter().all(|q| q.y < -r)
                || pts.iter().all(|q| q.y > r)
            {
                continue;
            }
            selected += 1;
            if selected > MAX_STRIP_FACES {
                return false;
            }
            corners.extend(
                pts.into_iter()
                    .filter(|p| (-r..=r).contains(&p.y))
                    .map(|p| p.y),
            );
            let [a, b, c] = pts;
            lines.extend([[a, b], [b, c], [c, a]]);
        }
        corners.extend([-r, 0., r]);
        for (i, [a, b]) in lines.iter().copied().enumerate() {
            let p = b - a;
            if p.x.abs() > XY_EPS {
                for x in [-depth, depth] {
                    let s = (x - a.x) / p.x;
                    let y = a.y + s * p.y;
                    if (0. ..=1.).contains(&s) && (-r..=r).contains(&y) {
                        corners.push(y);
                    }
                }
            }
            for &[c, d] in &lines[..i] {
                let q = d - c;
                let den = p.perp_dot(q);
                if den.abs() < 1e-10 {
                    continue;
                }
                let s = (c - a).perp_dot(q) / den;
                let v = (c - a).perp_dot(p) / den;
                if !(0. ..=1.).contains(&s) || !(0. ..=1.).contains(&v) {
                    continue;
                }
                let point = a + p * s;
                if (-depth..=depth).contains(&point.x) && (-r..=r).contains(&point.y) {
                    corners.push(point.y);
                }
            }
        }
        corners.sort_unstable_by(f64::total_cmp);
        corners.dedup_by(|a, b| (*a - *b).abs() <= XY_EPS);
        if corners.len() > 256 {
            return false;
        }
        let lane = |y: f64| {
            let p = middle + t * y;
            supported(p - n * depth, p + n * depth)
        };
        corners.iter().copied().all(lane) && corners.windows(2).all(|w| lane((w[0] + w[1]) * 0.5))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn faces(x: [f32; 2], z: f32, group: u32) -> impl Iterator<Item = ([[f32; 3]; 3], u32)> {
        let [a, b, c, d] = [[x[0], -2., z], [x[1], -2., z], [x[1], 2., z], [x[0], 2., z]];
        [[a, b, c], [a, c, d]]
            .into_iter()
            .map(move |face| (face, group))
    }

    #[test]
    fn real_streamed_support_can_be_followed_but_does_not_mint_a_ground_step() {
        let terrain =
            Terrain::from_walk_source(faces([-4., 4.], 0., 1).chain(faces([0., 4.], 0.08, 0)));
        let a = DVec2::new(-0.01, 0.3);
        let b = DVec2::new(0.01, 0.3);
        assert!(terrain.walk_trace(a, b, 0., 0.78, 0.18).is_none());
        let t = terrain
            .walk_trace(b, b + DVec2::X * 0.01, 0.08, 0.78, 0.18)
            .unwrap();
        assert!(t.step.is_none() && (t.end_z - 0.08).abs() < 1e-6);
    }

    #[test]
    fn explicit_physical_support_never_rescues_fake_seams_or_overprints() {
        let a = DVec2::new(-0.005, 0.3);
        let b = DVec2::new(0.005, 0.3);
        let welded = Terrain::from_physical_walk_source(
            faces([-4., 0.], 0., 1).chain(faces([0., 4.], 0., 1)));
        assert!(welded.walk_trace(a, b, 0., 0.78, 0.18).unwrap().step.is_none());
        let authored_curb = Terrain::from_physical_walk_source(
            faces([-4., 0.], 0., 1).chain(faces([0., 4.], 0.145, 1)));
        let curb = authored_curb.walk_trace(a, b, 0., 0.78, 0.18).unwrap().step.unwrap();
        assert!((curb.rise - 0.145).abs() < 1e-6);
        let gap = Terrain::from_physical_walk_source(
            faces([-4., 0.], 0., 1).chain(faces([0.0005, 4.], 0., 1)));
        assert!(gap.walk_trace(a, b, 0., 0.78, 0.18).is_none());
        let false_apex = Terrain::from_physical_walk_source(
            faces([-4., 4.], 0., 1).chain(faces([0., 0.00006], 0.052, 1)));
        assert!(false_apex.walk_trace(a, b, 0., 0.78, 0.18).is_none());
    }

    #[test]
    fn ordinary_same_mesh_seams_need_exact_backing_not_just_close_endpoints() {
        let a = DVec2::new(-0.005, 0.3);
        let b = DVec2::new(0.005, 0.3);
        let top_join = || faces([-4., 0.], 0.005, 1).chain(faces([0.0005, 4.], 0.005, 1));
        let backed = Terrain::from_walk_source(top_join().chain(faces([-4., 4.], 0., 2)));
        assert!(backed
            .walk_trace(a, b, 0.005, 0.78, 0.18)
            .unwrap()
            .step
            .is_none());
        let uncovered = Terrain::from_walk_source(top_join());
        assert!(uncovered.walk_trace(a, b, 0.005, 0.78, 0.18).is_none());
        let apparent_deck = Terrain::from_walk_source(
            faces([-4., 0.], 0.005, 1)
                .chain(faces([0.0005, 4.], 0.005, 0))
                .chain(faces([-4., 4.], 0., 2)),
        );
        assert!(apparent_deck.walk_trace(a, b, 0.005, 0.78, 0.18).is_none());
        let shared = Terrain::from_walk_source(faces([-4., 4.], 0., 1).chain(faces(
            [0., 0.00006],
            0.052,
            1,
        )));
        assert!(shared
            .walk_trace(a, b, 0., 0.78, 0.18)
            .unwrap()
            .step
            .is_none());
        let distinct = Terrain::from_walk_source(faces([-4., 4.], 0., 1).chain(faces(
            [0., 0.00006],
            0.052,
            2,
        )));
        assert!(distinct.walk_trace(a, b, 0., 0.78, 0.18).is_none());
    }
}
