//! Private eager Worker transfer. Node order, leaf order and all bounds survive unchanged.
use super::{Bounds, Node, NodeKind, Terrain, Triangle};
use anyhow::{ensure, Result};
use bytemuck::{Pod, Zeroable};
use glam::DVec3;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Face {
    vertices: [[f32; 3]; 3],
    support_group: u32,
    bounds: [f32; 6],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Entry {
    bounds: [f32; 6],
    first: u32,
    second: u32,
    leaf: u32,
}

pub(crate) const STRIDES: [usize; 2] = [std::mem::size_of::<Face>(), std::mem::size_of::<Entry>()];

impl Bounds {
    fn encoded(self) -> [f32; 6] {
        // These extrema are minima/maxima of decoded f32 vertices; no precision is lost.
        let [x, y, z] = self.min.to_array().map(|v| v as f32);
        let [a, b, c] = self.max.to_array().map(|v| v as f32);
        [x, y, z, a, b, c]
    }

    fn decoded([x, y, z, a, b, c]: [f32; 6]) -> Result<Self> {
        let min = DVec3::new(x as f64, y as f64, z as f64);
        let max = DVec3::new(a as f64, b as f64, c as f64);
        ensure!(min.is_finite() && max.is_finite() && min.cmple(max).all(), "invalid eager terrain bounds");
        Ok(Self { min, max })
    }
}

impl Terrain {
    pub(crate) fn prepared_fields(&self) -> [Vec<u8>; 2] {
        let faces: Vec<_> = self.triangles.iter().map(|t| Face {
            vertices: t.vertices, support_group: t.support_group, bounds: t.bounds.encoded(),
        }).collect();
        let entries: Vec<_> = self.nodes.iter().map(|n| {
            let (first, second, leaf) = match &n.kind {
                NodeKind::Leaf(r) => (r.start, r.end, 1),
                NodeKind::Branch(a, b) => (*a, *b, 0),
            };
            Entry { bounds: n.bounds.encoded(), first: first as u32, second: second as u32, leaf }
        }).collect();
        [bytemuck::cast_slice(&faces).to_vec(), bytemuck::cast_slice(&entries).to_vec()]
    }
}

pub(crate) struct Receiver {
    terrain: Terrain,
    parents: Vec<bool>,
    depth: Vec<u8>,
    counts: [usize; 2],
    next_face: usize,
    parent_count: usize,
}

impl Receiver {
    pub(crate) fn new(lengths: [usize; 2]) -> Result<Self> {
        let counts = [lengths[0] / STRIDES[0], lengths[1] / STRIDES[1]];
        let mut terrain = Terrain::default();
        terrain.triangles.try_reserve_exact(counts[0])?;
        terrain.nodes.try_reserve_exact(counts[1])?;
        let mut parents = Vec::new();
        let mut depth = Vec::new();
        parents.try_reserve_exact(counts[1])?;
        depth.try_reserve_exact(counts[1])?;
        Ok(Self { terrain, parents, depth, counts, next_face: 0, parent_count: 0 })
    }

    pub(crate) fn write(&mut self, kind: usize, bytes: &[u8]) -> Result<()> {
        if kind == 0 {
            for bytes in bytes.chunks_exact(STRIDES[0]) {
                let face: Face = bytemuck::pod_read_unaligned(bytes);
                self.terrain.triangles.push(Triangle {
                    vertices: face.vertices,
                    support_group: face.support_group,
                    bounds: Bounds::decoded(face.bounds)?,
                });
            }
        } else {
            for bytes in bytes.chunks_exact(STRIDES[1]) {
                let entry: Entry = bytemuck::pod_read_unaligned(bytes);
                let a = entry.first as usize;
                let b = entry.second as usize;
                let (kind, depth) = match entry.leaf {
                    1 => {
                        ensure!(a == self.next_face && a < b && b <= self.counts[0], "invalid eager terrain leaf");
                        self.next_face = b;
                        (NodeKind::Leaf(a..b), 1)
                    }
                    0 => {
                        ensure!(a != b && a < self.parents.len() && b < self.parents.len()
                            && !self.parents[a] && !self.parents[b], "invalid eager terrain children");
                        self.parents[a] = true;
                        self.parents[b] = true;
                        self.parent_count += 2;
                        let depth = self.depth[a].max(self.depth[b]) + 1;
                        ensure!(depth <= 32, "eager terrain depth exceeds cap");
                        (NodeKind::Branch(a, b), depth)
                    }
                    _ => anyhow::bail!("invalid eager terrain entry kind"),
                };
                self.terrain.nodes.push(Node { bounds: Bounds::decoded(entry.bounds)?, kind });
                self.parents.push(false);
                self.depth.push(depth);
            }
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<Terrain> {
        ensure!(
            self.next_face == self.counts[0] && self.terrain.triangles.len() == self.counts[0]
                && self.terrain.nodes.len() == self.counts[1]
                && self.parent_count == self.counts[1].saturating_sub(1),
            "incomplete eager terrain"
        );
        Ok(self.terrain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prepared_bvh_preserves_intersection_and_support_order() {
        let original = Terrain::from_walk_source((0..120).map(|i| {
            let x = (i % 12) as f32;
            let y = (i / 12) as f32;
            ([[x,y,3.], [x+1., y, 4.], [x,y+1., 3.]], (i+1) as u32)
        }));
        let transfer = original.prepared_fields();
        let mut receiver = Receiver::new(transfer.each_ref().map(Vec::len)).unwrap();
        for (kind, field) in transfer.iter().enumerate() {
            for chunk in field.chunks(3*STRIDES[kind]) { receiver.write(kind, chunk).unwrap(); }
        }
        let received = receiver.finish().unwrap();
        assert_eq!(received.prepared_fields(), transfer);
        for i in 0..12 {
            for j in 0..10 {
                let p = [i as f64+0.25,j as f64+0.4];
                assert_eq!(received.height(p), original.height(p));
            }
        }
    }

    #[test]
    fn bad_transfer_never_yields_a_cyclic_node() {
        let mut receiver = Receiver::new([0,STRIDES[1]]).unwrap();
        let node = Entry { bounds: [0.;6], first:0, second:0, leaf:0 };
        assert!(receiver.write(1, bytemuck::bytes_of(&node)).is_err());
    }
}
