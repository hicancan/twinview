//! Private in-memory Worker ABI. This is not a wire-pack format.
//! The only large payloads crossing the thread boundary are ready-to-upload arrays.
use super::*;

/// R: bit 0 hides the retired coarse instance, bit 1 all shells, bit 2 highlights.
/// G: room state (0..3), bit 2 highlights a room. The extra texel is the unowned sentinel.
pub(crate) fn flags(s: &Scene, opened: Option<u16>) -> Vec<[u8; 4]> {
    let n = (s
        .manifest
        .buildings
        .len()
        .max(s.manifest.rooms.len())
        .min(65535)
        + 1)
    .div_ceil(256)
        * 256;
    let mut v = vec![[0; 4]; n];
    for &id in &s.hidden {
        if id != NO_ID {
            v[id as usize + 1][0] |= 1
        }
    }
    for id in s.appearance.hidden_buildings.iter().copied().chain(opened) {
        if id != NO_ID {
            v[id as usize + 1][0] |= 2
        }
    }
    for (&id, &state) in &s.appearance.states {
        v[id as usize + 1][1] = state
    }
    match s.appearance.highlight {
        Some(Highlight::Building(id)) => v[id as usize + 1][0] |= 4,
        Some(Highlight::Room(id)) => v[id as usize + 1][1] |= 4,
        None => {}
    }
    v
}

// Native paths use the same immutable GPU batches and flags, but do not cross a JS Worker boundary.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use wire::*;
#[cfg(any(target_arch = "wasm32", test))]
mod wire {
    use super::*;
    use bytemuck::{Pod, Zeroable};
    use serde::{Deserialize, Serialize};
    #[derive(Serialize, Deserialize)]
    pub(crate) struct Header {
        pub lengths: [usize; 5], // bytes: vertices, indices, canopy instances, pick records, support
        bounds: Option<(Vec3, Vec3)>,
        crowns: Option<(Vec3, Vec3)>,
        bases: Option<(f32, f32)>,
        legacy: usize,
        pub(crate) roofs: Vec<(u16, Option<Vec3>)>,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Pod, Zeroable)]
    struct PickWire {
        building: u16,
        room: u16,
        start: u32,
        end: u32,
        lo: [f32; 3],
        hi: [f32; 3],
        base: f32,
        coarse: u32,
    }
    pub(crate) struct Packet {
        pub header: Header,
        pub fields: [Vec<u8>; 5],
    }
    impl Packet {
        pub(crate) fn from_geometry(
            g: &Geometry,
            roofs: Vec<(u16, Option<Vec3>)>,
            support: &[[[f32; 3]; 3]],
        ) -> Self {
            let p: Vec<_> = g
                .pick
                .iter()
                .map(|s| PickWire {
                    building: s.building,
                    room: s.room,
                    start: s.indexes.start as u32,
                    end: s.indexes.end as u32,
                    lo: s.min.to_array(),
                    hi: s.max.to_array(),
                    base: s.base_z.unwrap_or(f32::NAN),
                    coarse: s.coarse as u32,
                })
                .collect();
            let fields = [
                bytemuck::cast_slice(&g.v).to_vec(),
                bytemuck::cast_slice(&g.i).to_vec(),
                bytemuck::cast_slice(&g.crowns).to_vec(),
                bytemuck::cast_slice(&p).to_vec(),
                bytemuck::cast_slice(support).to_vec(),
            ];
            let header = Header {
                lengths: fields.each_ref().map(Vec::len),
                bounds: g.bounds,
                crowns: g.crown_bounds,
                bases: g.building_bases,
                legacy: g.legacy_foliage_bytes,
                roofs,
            };
            Self { header, fields }
        }
    }
    impl Scene {
        pub(crate) fn packet(&mut self, id: usize, bytes: &[u8]) -> Result<Packet> {
            self.add(id, bytes)?;
            Ok(self.build_packet(id))
        }
        pub(crate) fn stream_packet(&mut self, id: usize, bytes: &[u8]) -> Result<Packet> {
            ensure!(self.sections.is_empty(), "stream producer must not hold detail");
            self.add_section(id, bytes, true)?;
            let eager_context = std::mem::take(&mut self.building_meta.by_context);
            self.building_meta.index_context(&self.sections[&id]);
            let packet = self.build_packet(id);
            self.building_meta.by_context = eager_context;
            self.sections.remove(&id);
            for &building in &self.manifest.chunks[id].buildings { self.hidden.remove(&building); }
            if let Ok(roofs) = self.roofs.get_mut() {
                for &(building, _) in &packet.header.roofs { roofs.remove(&building); }
            }
            Ok(packet)
        }
        fn build_packet(&self, id: usize) -> Packet {
            let g = self.gpu_geometry(Some(id));
            let s = &self.sections[&id];
            let mut buildings: std::collections::BTreeSet<_> =
                self.manifest.chunks[id].buildings.iter().copied().collect();
            buildings.extend(
                s.instances
                    .iter()
                    .map(|v| v.building)
                    .filter(|b| *b != NO_ID),
            );
            let roofs = buildings
                .into_iter()
                .map(|b| (b, self.building_top(b, 1.).map(Vec3::from_array)))
                .collect();
            let mut support = Vec::<[[f32; 3]; 3]>::new();
            for inst in &s.instances {
                if let Some(mesh) = self.route_mesh(s, inst, false) {
                    for t in mesh.idx.chunks_exact(3) {
                        let [a, b, c] = [t[0], t[1], t[2]].map(|ix| {
                            inst.q * Vec3::from_array(mesh.verts[ix as usize].position) + inst.pos
                        });
                        if (b - a).cross(c - a).z.abs() >= 1e-8 {
                            support.push([a.to_array(), b.to_array(), c.to_array()]);
                        }
                    }
                }
            }
            Packet::from_geometry(&g, roofs, &support)
        }
        pub(crate) fn evict_packet(&mut self, id: usize) -> Result<()> {
            let chunk = self.manifest.chunks.get(id).context("unknown detail")?;
            ensure!(self.sections.remove(&id).is_some(), "tile not installed");
            self.prepared_support.remove(&id);
            if let Ok(roofs) = self.roofs.get_mut() {
                for building in &chunk.buildings {
                    self.hidden.remove(building);
                    roofs.remove(building);
                    if let Some(roof) = self.eager_support.as_ref().and_then(|e| e.coarse_roofs.get(building)) {
                        roofs.insert(*building, *roof);
                    }
                }
            }
            Ok(())
        }
        pub(crate) fn commit_packet(
            &mut self,
            id: usize,
            prepared: Header,
            support: Vec<[[f32; 3]; 3]>,
        ) -> Result<()> {
            let c = self.manifest.chunks.get(id).context("unknown detail")?;
            ensure!(self.manifest.ground_support.is_none() || support.is_empty(),
                    "visual detail cannot supply authoritative ground support");
            ensure!(!self.sections.contains_key(&id), "tile already installed");
            self.hidden.extend(c.buildings.iter().copied());
            self.sections.insert(
                id,
                Section {
                    meshes: Vec::new(),
                    instances: Vec::new(),
                },
            );
            if !support.is_empty() {
                self.prepared_support.insert(id, support);
            }
            if let Ok(roofs) = self.roofs.get_mut() {
                roofs.extend(prepared.roofs);
            }
            if self.sections.len() == self.manifest.chunks.len() {
                self.building_meta.ground = None;
            }
            Ok(())
        }
    }

    pub(crate) struct Receiving {
        pub header: Header,
        pub geometry: Geometry,
        pub support: Vec<[[f32; 3]; 3]>,
        pub received: [usize; 5],
    }
    pub(crate) const STRIDES: [usize; 5] = [
        std::mem::size_of::<Vertex>(),
        4,
        std::mem::size_of::<Crown>(),
        std::mem::size_of::<PickWire>(),
        36,
    ];
    // The caller validates alignment of the *length*. Bindgen may still pass
    // an address with byte alignment, so do not transmute its allocation.
    pub(crate) fn append<T: Pod>(dst: &mut Vec<T>, b: &[u8]) {
        if let Ok(data) = bytemuck::try_cast_slice(b) {
            dst.extend_from_slice(data)
        } else {
            dst.extend(b.chunks_exact(std::mem::size_of::<T>()).map(bytemuck::pod_read_unaligned::<T>))
        }
    }

    impl Receiving {
        pub fn new(h: Header) -> Result<Self> {
            // Only our compiled Worker produces this header. Reject an accidental ABI mix before allocating.
            ensure!(
                h.lengths
                    .iter()
                    .zip(STRIDES)
                    .all(|(&n, s)| n % s == 0 && n <= 256 * 1024 * 1024),
                "invalid prepared buffer"
            );
            let mut g = Geometry {
                bounds: h.bounds,
                crown_bounds: h.crowns,
                building_bases: h.bases,
                legacy_foliage_bytes: h.legacy,
                ..Default::default()
            };
            g.v.try_reserve_exact(h.lengths[0] / STRIDES[0])?;
            g.i.try_reserve_exact(h.lengths[1] / 4)?;
            g.crowns.try_reserve_exact(h.lengths[2] / STRIDES[2])?;
            g.pick.try_reserve_exact(h.lengths[3] / STRIDES[3])?;
            let mut support = Vec::new();
            support.try_reserve_exact(h.lengths[4] / 36)?;
            Ok(Self {
                header: h,
                geometry: g,
                support,
                received: [0; 5],
            })
        }
        pub fn write(&mut self, kind: usize, offset: usize, bytes: &[u8]) -> Result<()> {
            ensure!(
                kind < 5
                    && bytes.len() % STRIDES[kind] == 0
                    && self.received[kind] == offset
                    && bytes.len() <= self.header.lengths[kind] - offset,
                "invalid prepared upload slice"
            );
            match kind {
                0 => append(&mut self.geometry.v, bytes),
                1 => append(&mut self.geometry.i, bytes),
                2 => append(&mut self.geometry.crowns, bytes),
                3 => {
                    let count = self.header.lengths[1] / 4;
                    for b in bytes.chunks_exact(STRIDES[3]) {
                        let p: PickWire = bytemuck::pod_read_unaligned(b);
                        ensure!(
                            p.start <= p.end && p.end as usize <= count,
                            "invalid pick index range"
                        );
                        self.geometry.pick.push(PickMesh {
                            building: p.building,
                            room: p.room,
                            indexes: p.start as usize..p.end as usize,
                            min: Vec3::from_array(p.lo),
                            max: Vec3::from_array(p.hi),
                            base_z: p.base.is_finite().then_some(p.base),
                            coarse: p.coarse != 0,
                        });
                    }
                }
                4 => append(&mut self.support, bytes),
                _ => unreachable!(),
            }
            self.received[kind] += bytes.len();
            Ok(())
        }
    }
}
