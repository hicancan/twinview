//! The derived door apertures embedded in the scene manifest.
//! A record describes geometry, not permission to ignore walls or terrain.
use anyhow::{ensure, Result};
use glam::DVec2;
use serde::Deserialize;
use std::collections::BTreeSet;

pub(crate) const REFERENCE_TOLERANCE_M: f64 = 0.015;
const WALL_TOLERANCE_M: f64 = 0.001;
pub(crate) const FRAME_M: f64 = 0.02;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoorRegistry {
    pub format: String,
    pub apertures: Vec<DoorAperture>,
    pub materials: DoorMaterials,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoorMaterials {
    pub frame: usize,
    pub leaf: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoorAperture {
    pub id: String,
    pub building: String,
    pub floor: String,
    pub level: i32,
    pub room: Option<String>,
    pub entrance: Option<String>,
    pub inferred: bool,
    pub closed: bool,
    /// Unmoved registry longitude/latitude; the rounded graph is bound here.
    pub anchor: [f64; 2],
    /// Clear opening in local projected metres. The owning side is to the left.
    pub span: [[f64; 2]; 2],
    /// Both rendered and physical floors use the same local vertical datum.
    pub base_m: f64,
    pub height_m: f64,
    #[serde(default = "single")]
    pub leaves: u8,
    /// Bounded wall-normal trim, only for a graph-witnessed inferred exterior.
    pub reveal_m: Option<[f64; 2]>,
    pub shell_setback_m: Option<f64>,
    pub jamb_depths_m: Option<[f64; 2]>,
    #[serde(default)]
    pub hinge_at_end: bool,
}
fn single() -> u8 {
    1
}

impl DoorRegistry {
    pub(crate) fn validate(
        &self,
        buildings: &[String],
        rooms: &[String],
        materials: usize,
    ) -> Result<()> {
        ensure!(
            self.format == "twinview-doors/1"
                && self.apertures.len() <= 8192
                && self.materials.frame < materials
                && self.materials.leaf < materials,
            "unsupported door registry, aperture budget or materials"
        );
        let buildings: BTreeSet<_> = buildings.iter().map(String::as_str).collect();
        let rooms: BTreeSet<_> = rooms.iter().map(String::as_str).collect();
        let mut ids = BTreeSet::new();
        let mut contacts = BTreeSet::new();
        let text = |s: &str| !s.is_empty() && s.chars().count() <= 256;
        for d in &self.apertures {
            let [a, b] = d.ends();
            let lonlat = d.anchor;
            ensure!(
                text(&d.id)
                    && ids.insert(&d.id)
                    && buildings.contains(d.building.as_str())
                    && text(&d.floor)
                    && d.floor
                        .rsplit_once('/')
                        .is_some_and(|(b, _)| b == d.building)
                    && d.level != 0
                    && (-256..=256).contains(&d.level)
                    && match (&d.room, &d.entrance) {
                        (Some(r), None) => rooms.contains(r.as_str()),
                        (None, Some(e)) =>
                            text(e) && e.starts_with(&format!("{}/entrance/", d.building)),
                        _ => false,
                    }
                    && (-180. ..=180.).contains(&lonlat[0])
                    && (-90. ..=90.).contains(&lonlat[1])
                    && a.abs().cmple(DVec2::splat(100_000.)).all()
                    && b.abs().cmple(DVec2::splat(100_000.)).all()
                    && (0.49 - 1e-8..=4. + 1e-8).contains(&a.distance(b))
                    && (-2000. ..=2000.).contains(&d.base_m)
                    && (1.8..=5.).contains(&d.height_m)
                    && matches!(d.leaves, 1 | 2)
                    && match (d.reveal_m, d.shell_setback_m) {
                        (None, None) => d.jamb_depths_m.is_none(),
                        (Some([lo, hi]), Some(shell)) =>
                            d.entrance.is_some()
                                && d.inferred
                                && d.leaves == 2
                                && (a.distance(b) - 1.8).abs() <= 1e-5
                                && (d.height_m - 2.4).abs() <= 1e-8
                                && (-1.85..=-0.12).contains(&lo)
                                && (0.12..=1.85).contains(&hi)
                                && shell.abs() <= 1.35
                                && lo <= shell
                                && shell <= hi
                                && d.jamb_depths_m.is_some_and(|ends| {
                                    ends.iter().all(|z| (lo..=hi).contains(z))
                                }),
                        _ => false,
                    }
                    && contacts.insert((
                        &d.building,
                        d.level,
                        (lonlat[0] * 1e7).round() as i64,
                        (lonlat[1] * 1e7).round() as i64
                    )),
                "invalid or duplicate scene door aperture: {}",
                d.id
            );
        }
        Ok(())
    }
}

impl DoorAperture {
    pub(crate) fn ends(&self) -> [DVec2; 2] {
        self.span.map(DVec2::from_array)
    }

    pub(crate) fn center(&self) -> DVec2 {
        let [a, b] = self.ends();
        (a + b) * 0.5
    }

    /// A descriptor cannot cut another ring, a corner, or a parallel face.
    /// Distances are absolute metres along this edge and preserve its winding.
    pub(crate) fn cut_on(&self, a: DVec2, b: DVec2) -> Option<[f64; 2]> {
        Self::cut_edge(self.ends(), a, b)
    }

    pub(crate) fn cut_edge(span: [DVec2; 2], a: DVec2, b: DVec2) -> Option<[f64; 2]> {
        let l = a.distance(b);
        if l <= 2. * FRAME_M {
            return None;
        }
        let along = (b - a) / l;
        let [pa, pb] = span.map(|p| p - a);
        if pa.perp_dot(along).abs() > WALL_TOLERANCE_M
            || pb.perp_dot(along).abs() > WALL_TOLERANCE_M
        {
            return None;
        }
        let p = pa.dot(along);
        let q = pb.dot(along);
        let (lo, hi) = (p.min(q), p.max(q));
        (FRAME_M - WALL_TOLERANCE_M <= lo && hi <= l - FRAME_M + WALL_TOLERANCE_M)
            .then_some([lo, hi])
    }
}

#[derive(Clone, Copy)]
pub(crate) struct DoorBox {
    /// Wall coordinates: along from the first jamb, inwards, metres above floor.
    pub along: [f64; 2],
    pub inward: [f64; 2],
    pub up: [f64; 2],
    pub is_leaf: bool,
}

impl DoorAperture {
    pub(crate) fn boxes(&self) -> impl Iterator<Item = DoorBox> {
        let [a, b] = self.ends();
        let w = a.distance(b);
        let h = self.height_m;
        let t = 0.06;
        let depth = [-0.0525, 0.0525];
        let frame = |along, inward, up| {
            Some(DoorBox {
                along,
                inward,
                up,
                is_leaf: false,
            })
        };
        let leaf = |along, inward| {
            Some(DoorBox {
                along,
                inward,
                up: [0., h],
                is_leaf: true,
            })
        };
        let setback = self.shell_setback_m.unwrap_or(0.);
        let reveal = [setback.min(0.), setback.max(0.)];
        let head = [h, h + FRAME_M];
        let jamb = [0., h + FRAME_M];
        let has_reveal = setback.abs() > 0.001;
        let make_return = |x, at: f64| {
            (at.abs() > 0.001)
                .then(|| frame(x, [at.min(0.), at.max(0.)], [0., h]))
                .flatten()
        };
        let [left_setback, right_setback] = self.jamb_depths_m.unwrap_or([setback; 2]);
        let leaves = match (self.leaves, self.closed, self.hinge_at_end) {
            (2, false, _) => [
                leaf([-t, 0.], [0., w * 0.5]),
                leaf([w, w + t], [0., w * 0.5]),
            ],
            (2, true, _) => [
                leaf([0., w * 0.5 - 0.004], [-t * 0.5, t * 0.5]),
                leaf([w * 0.5 + 0.004, w], [-t * 0.5, t * 0.5]),
            ],
            (_, true, _) => [leaf([0., w], [-t * 0.5, t * 0.5]), None],
            (_, false, true) => [leaf([w, w + t], [0., w]), None],
            _ => [leaf([-t, 0.], [0., w]), None],
        };
        [
            frame([-FRAME_M, 0.], depth, jamb),
            frame([w, w + FRAME_M], depth, jamb),
            frame([0., w], depth, head),
            make_return([-FRAME_M, 0.], left_setback),
            make_return([w, w + FRAME_M], right_setback),
            has_reveal.then(|| frame([0., w], reveal, head)).flatten(),
            leaves[0],
            leaves[1],
        ]
        .into_iter()
        .flatten()
    }

    pub(crate) fn box_plan(&self, piece: DoorBox) -> [DVec2; 4] {
        let [a, b] = self.ends();
        let step = (b - a).normalize();
        let normal = step.perp();
        let [l, r] = piece.along;
        let [front, back] = piece.inward;
        [(l, front), (r, front), (r, back), (l, back)].map(|(u, v)| a + u * step + v * normal)
    }
}
