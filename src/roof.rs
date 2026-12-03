//! A label anchor on the decoded building mesh, not its authoring-height estimate.
use glam::{Vec2, Vec3};

fn area([a, b, c]: [Vec3; 3]) -> f32 {
    (b - a).truncate().perp_dot((c - a).truncate())
}

fn height_at([a, b, c]: [Vec3; 3], p: Vec2, area: f32) -> Option<f32> {
    let ab = (b - a).truncate();
    let ac = (c - a).truncate();
    let d = p - a.truncate();
    let u = d.perp_dot(ac) / area;
    let v = ab.perp_dot(d) / area;
    let w = 1. - u - v;
    (u >= -1e-6 && v >= -1e-6 && w >= -1e-6).then(|| a.z + (b.z - a.z) * u + (c.z - a.z) * v)
}

pub(crate) fn anchor(faces: impl IntoIterator<Item = [Vec3; 3]>) -> Option<Vec3> {
    let faces: Vec<_> = faces
        .into_iter()
        .filter_map(|t| {
            let area = area(t);
            (t.iter().all(|v| v.is_finite()) && area.is_finite() && area > 1e-5)
                .then_some((t, area))
        })
        .collect();
    let largest_area = faces.iter().map(|(_, area)| *area).reduce(f32::max)?;
    let mut best: Option<(Vec3, f32)> = None;
    for &(t, area) in &faces {
        // Prefer an upper, substantial roof patch over a trim strip, fitting or rail.
        if area < largest_area * 0.1 {
            continue;
        }
        let [a, b, c] = t;
        let weights = [
            (b - c).truncate().length(),
            (a - c).truncate().length(),
            (a - b).truncate().length(),
        ];
        let perimeter: f32 = weights.iter().sum();
        let p = (a * weights[0] + b * weights[1] + c * weights[2]) / perimeter;
        let clearance = area / perimeter;
        if best.is_none_or(|(prior, gap)| {
            p.z > prior.z + 0.05 || ((p.z - prior.z).abs() <= 0.05 && clearance > gap)
        }) {
            best = Some((p, clearance));
        }
    }
    let (mut p, _) = best?;
    // At this exact XY, intersect the top envelope, including overlapping
    // pitched roofs and horizontal parapet caps. Holes remain holes.
    p.z = faces.iter()
        .filter_map(|&(t, area)| height_at(t, p.truncate(), area))
        .reduce(f32::max)
        .unwrap_or(p.z);
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchor_stays_inside_roof_and_uses_overlapping_surface() {
        let roof = [[0., 0., 4.], [12., 0., 6.], [0., 6., 5.]].map(Vec3::from_array);
        let wing = [[8., 8., 2.], [11., 8., 2.], [8., 11., 2.]].map(Vec3::from_array);
        let p = anchor([roof, wing]).unwrap();
        assert!(p.x > 0. && p.y > 0. && p.x / 12. + p.y / 6. < 1.);
        let cap = [
            [p.x - 0.1, p.y - 0.1, 9.],
            [p.x + 0.2, p.y - 0.1, 9.],
            [p.x - 0.1, p.y + 0.2, 9.],
        ].map(Vec3::from_array);
        let q = anchor([roof, wing, cap]).unwrap();
        assert_eq!(p.truncate(), q.truncate());
        assert!((q.z - 9.).abs() < 1e-5);
    }

    #[test]
    fn no_roof_on_vertical_or_downward_faces() {
        let vertical = [[0., 0., 0.], [1., 0., 0.], [0., 0., 3.]].map(Vec3::from_array);
        let underside = [[0., 0., 0.], [0., 1., 0.], [1., 0., 0.]].map(Vec3::from_array);
        assert_eq!(anchor([vertical, underside]), None);
    }
}
