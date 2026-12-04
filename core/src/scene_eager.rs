//! Compiled startup data shared by browser WASM variants, not a campus pack format.
use super::{prepared::{self, Header as MeshHeader, Packet, Receiving}, *};

use crate::{night::NightGround, terrain::prepared as terrain_wire};
use serde::{Deserialize, Serialize};

const ABI: u32 = 1;
const MAX_TOTAL: usize = 256 * 1024 * 1024;
pub(crate) const SLICE: usize = 256 * 1024;
pub(crate) const STRIDES: [usize; 11] = [
    prepared::STRIDES[0], prepared::STRIDES[1], prepared::STRIDES[2],
    prepared::STRIDES[3], prepared::STRIDES[4],
    prepared::STRIDES[0], prepared::STRIDES[1], 1,
    terrain_wire::STRIDES[0], terrain_wire::STRIDES[1], std::mem::size_of::<DryFace>(),
];

#[derive(Serialize, Deserialize)]
pub(crate) struct Header {
    abi: u32,
    world: MeshHeader,
    lamps: MeshHeader,
    lamp_size: [u32; 2],
    lamp_mapping: [f32; 4],
    lamp_count: usize,
    terrain_lengths: [usize; 2],
    dry_bytes: usize,
    building_metadata: Vec<u32>,
    building_ranges: Vec<Option<[f32; 2]>>,
    terrain_priority: Vec<usize>,
    lake: Option<(f32, Vec3, Vec3)>,
}

impl Header {
    fn lengths(&self) -> Result<[usize; STRIDES.len()]> {
        let [w, h] = self.lamp_size;
        ensure!(
            self.abi == ABI && (1..=2048).contains(&w) && (1..=2048).contains(&h)
                && self.world.lengths[4] == 0 && self.lamps.lengths[2..] == [0, 0, 0]
                && self.lamp_mapping.iter().all(|x| x.is_finite()),
            "invalid prepared eager header"
        );
        let [a, b, c, d, e] = self.world.lengths;
        let [x, y, ..] = self.lamps.lengths;
        let [i, j] = self.terrain_lengths;
        let lengths = [a, b, c, d, e, x, y, (w*h) as usize, i, j, self.dry_bytes];
        let mut total = 0usize;
        for (length, stride) in lengths.into_iter().zip(STRIDES) {
            ensure!(length % stride == 0 && length <= MAX_TOTAL - total, "invalid prepared eager array size");
            total += length;
        }
        Ok(lengths)
    }
}

pub(crate) struct Transfer {
    pub(crate) header: Header,
    pub(crate) fields: [Vec<u8>; STRIDES.len()],
}

pub(crate) struct Assets {
    pub(crate) world: Geometry,
    pub(crate) night: NightGround,
    pub(crate) lake: Option<WaterPlane>,
}

impl Scene {
    pub(crate) fn prepare_eager(&self) -> Result<Transfer> {
        ensure!(self.hidden.is_empty() && self.sections.is_empty() && self.eager_support.is_none(),
            "eager preparation must precede detail installation");
        let geometry = self.gpu_geometry(None);
        let night = NightGround::build(&geometry, &self.manifest);
        let mut building_ranges = Vec::with_capacity(self.manifest.buildings.len());
        for i in 0..self.manifest.buildings.len() {
            let id = u16::try_from(i).context("too many buildings for eager preparation")?;
            // Populate the *unflattened* immutable vertex-space roof entry.
            self.building_top(id, 1.);
            building_ranges.push(self.overlay_building_range(id).map(|(a,b)| [a,b]));
        }
        let roofs = self.roofs.read().map_err(|_| anyhow!("eager roof cache is unavailable"))?
            .iter().map(|(&id,&p)| (id,p)).collect();
        let world = Packet::from_geometry(&geometry, roofs, &[]);
        let lamps = Packet::from_geometry(&night.mesh, Vec::new(), &[]);
        let terrain = self.terrain.prepared_fields();
        // New packs transfer only their distinct physical support; old packs
        // still need the legacy faces to paint route lines, not for walking.
        let dry: Vec<_> = self.eager.instances.iter().enumerate().filter_map(|(id,i)| {
            self.route_mesh(&self.eager,i,true).map(|mesh| (id,i,mesh))
        }).flat_map(|(id,i,m)| m.idx.chunks_exact(3).filter_map(move |t| {
            let [a,b,c] = [t[0],t[1],t[2]].map(|n| i.q * Vec3::from_array(m.verts[n as usize].position) + i.pos);
            ((b-a).cross(c-a).z.abs() >= 1e-8).then(|| DryFace {
                positions: [a.to_array(),b.to_array(),c.to_array()], group: if i.support_only { 1 } else { 1+id as u32 },
            })
        })).collect();
        let dry = bytemuck::cast_slice(&dry).to_vec();
        let header = Header {
            abi: ABI, world: world.header, lamps: lamps.header,
            lamp_size: [night.width,night.height], lamp_mapping: night.mapping, lamp_count: night.count,
            terrain_lengths: terrain.each_ref().map(Vec::len), dry_bytes: dry.len(),
            building_metadata: self.building_meta.by_building.clone(), building_ranges,
            terrain_priority: self.priority.clone(),
            lake: self.reflection_plane().map(|w| (w.level,w.min,w.max)),
        };
        let [a,b,c,d,e] = world.fields;
        let [x,y,..] = lamps.fields;
        let [h,i] = terrain;
        let fields = [a,b,c,d,e,x,y,night.field,h,i,dry];
        ensure!(header.lengths()? == fields.each_ref().map(Vec::len), "invalid eager transfer lengths");
        Ok(Transfer {header,fields})
    }
}

pub(crate) struct Receiver {
    header: Header,
    manifest: Manifest,
    world: Receiving,
    lamps: Receiving,
    terrain: terrain_wire::Receiver,
    field: Vec<u8>,
    dry: Vec<DryFace>,
    received: [usize; STRIDES.len()],
    lengths: [usize; STRIDES.len()],
    failed: bool,
}
impl Receiver {
    pub(crate) fn new(manifest: Manifest, mut header: Header) -> Result<Self> {
        let lengths = header.lengths()?;
        manifest.pack_size()?;
        ensure!(
            header.building_metadata.len() == manifest.buildings.len()
                && header.building_ranges.len() == manifest.buildings.len()
                && header.terrain_priority.len() == manifest.chunks.len()
                && header.world.roofs.iter().all(|(id,_)| (*id as usize) < manifest.buildings.len()),
            "eager packet does not match manifest"
        );
        ensure!(manifest.ground_support.is_none() || lengths[10] != 0,
                "prepared eager packet is missing authoritative ground support");
        let mut seen = vec![false; manifest.chunks.len()];
        for &id in &header.terrain_priority {
            ensure!(id < seen.len() && !seen[id], "invalid eager priority");
            seen[id] = true;
        }
        let mut field = Vec::new();
        let mut dry = Vec::new();
        field.try_reserve_exact(lengths[7])?;
        dry.try_reserve_exact(lengths[10]/STRIDES[10])?;
        let world = Receiving::new(std::mem::replace(&mut header.world, mesh_empty()))?;
        let lamps = Receiving::new(std::mem::replace(&mut header.lamps, mesh_empty()))?;
        let terrain = terrain_wire::Receiver::new(header.terrain_lengths)?;
        Ok(Self { header,manifest,world,lamps,terrain,field,dry,received:[0;STRIDES.len()],lengths,failed:false })
    }
    pub(crate) fn write(&mut self, kind: usize, offset: usize, b: &[u8]) -> Result<()> {
        ensure!(!self.failed, "eager packet has already failed");
        ensure!(kind < STRIDES.len() && b.len() <= SLICE && b.len() % STRIDES[kind] == 0
            && self.received[kind] == offset && b.len() <= self.lengths[kind]-offset,
            "invalid eager upload slice");
        let result = match kind {
            0..=4 => self.world.write(kind,offset,b),
            5..=6 => self.lamps.write(kind-5,offset,b),
            7 => { self.field.extend_from_slice(b); Ok(()) }
            8..=9 => self.terrain.write(kind-8,b),
            10 => { prepared::append(&mut self.dry,b); Ok(()) }
            _ => unreachable!(),
        };
        if result.is_err() { self.failed = true; }
        result?;
        self.received[kind] += b.len();
        Ok(())
    }
    pub(crate) fn finish(self) -> Result<(Scene, Assets)> {
        ensure!(!self.failed && self.received == self.lengths, "incomplete eager upload");
        let Self { header,manifest,world,lamps,terrain,field,dry,.. } = self;
        if manifest.ground_support.is_some() {
            for face in &dry {
                let [a,b,c] = face.positions.map(|v| Vec3::from_array(v).as_dvec3());
                ensure!(face.group == 1 && a.is_finite() && b.is_finite() && c.is_finite()
                    && (b-a).cross(c-a).z > 1e-8, "invalid prepared physical ground support face");
            }
        }
        let [width,height] = header.lamp_size;
        let coarse_roofs: BTreeMap<_,_> = world.header.roofs.into_iter().collect();
        let scene = Scene {
            manifest,
            eager: Section{meshes:Vec::new(),instances:Vec::new()},
            palette:None, priority:header.terrain_priority,
            sections:BTreeMap::new(), hidden:HashSet::new(),
            appearance:RoomAppearance::default(),room_schedule:None,
            building_meta:BuildingMetadata {
                by_building:header.building_metadata,by_context:BTreeMap::new(),ground:None,fallback:0,
            },
            roofs:RwLock::new(coarse_roofs.clone()),
            terrain:terrain.finish()?,
            prepared_support:BTreeMap::new(),
            eager_support:Some(EagerSupport{building_ranges:header.building_ranges,dry,coarse_roofs}),
        };
        let assets = Assets {
            world:world.geometry,
            night:NightGround{mesh:lamps.geometry,field,width,height,mapping:header.lamp_mapping,count:header.lamp_count},
            lake:header.lake.map(|(level,min,max)| WaterPlane{level,min,max}),
        };
        Ok((scene,assets))
    }
}

fn mesh_empty() -> MeshHeader {
    Packet::from_geometry(&Geometry::default(), Vec::new(), &[]).header
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_actual() -> Option<(String,Scene)> {
        let folder = std::env::var_os("TWIN_PACK_DIR")?;
        let folder = std::path::Path::new(&folder);
        let raw = std::fs::read_to_string(folder.join("manifest.json")).unwrap();
        let mut pack = std::fs::File::open(folder.join("twin.pack")).unwrap();
        let manifest: Manifest = serde_json::from_str(&raw).unwrap();
        let eager = manifest.eager.read(&mut pack).unwrap();
        Some((raw,Scene::from_manifest(manifest,&eager).unwrap()))
    }

    fn verify_parts(a: &Geometry, b: &Geometry) {
        assert_eq!(&a.i, &b.i);
        assert_eq!(bytemuck::cast_slice::<_,u8>(&a.v),bytemuck::cast_slice::<_,u8>(&b.v));
        assert_eq!(bytemuck::cast_slice::<_,u8>(&a.crowns),bytemuck::cast_slice::<_,u8>(&b.crowns));
        assert_eq!(a.bounds,b.bounds);
        assert_eq!(a.crown_bounds,b.crown_bounds);
        assert_eq!(a.building_bases,b.building_bases);
        assert_eq!(a.pick.len(),b.pick.len());
        for (a,b) in a.pick.iter().zip(&b.pick) {
            assert_eq!((a.building,a.room,&a.indexes,a.min,a.max,a.base_z,a.coarse),
                       (b.building,b.room,&b.indexes,b.min,b.max,b.base_z,b.coarse));
        }
    }

    #[test]
    #[ignore = "generate plain/decorated packs with the physical support fixture"]
    fn physical_eager_fixture_matches_native_and_worker_without_using_paint() {
        use glam::DVec2;
        fn load(root: &std::path::Path, kind: &str) -> (String, Scene) {
            let dir = root.join(kind);
            let raw = std::fs::read_to_string(dir.join("manifest.json")).unwrap();
            let mut pack = std::fs::File::open(dir.join("twin.pack")).unwrap();
            let manifest: Manifest = serde_json::from_str(&raw).unwrap();
            let eager = manifest.eager.read(&mut pack).unwrap();
            let scene = Scene::from_manifest(manifest,&eager).unwrap();
            (raw,scene)
        }
        let root = std::path::PathBuf::from(std::env::var_os("PHYSICAL_SUPPORT_FIXTURE_DIR").unwrap());
        let (_, plain) = load(&root, "plain");
        let (raw, painted) = load(&root, "decorated");
        let scope = [0.,0.,12.,4.];
        let proof = plain.physical_walk_surface(scope).unwrap();
        assert!(plain.gpu_geometry(None).i.is_empty());
        assert!(!painted.gpu_geometry(None).i.is_empty());
        for scene in [&plain, &painted] {
            let dry = scene.physical_walk_surface(scope).unwrap();
            assert_eq!(dry.prepared_fields(), proof.prepared_fields());
            assert_eq!(dry.height([2.075,2.5]),Some(0.)); // Painted strip is not a rise.
            assert_eq!(dry.height([4.5,1.5]),None);       // A visual cover cannot bridge the real hole.
            let flat = dry.walk_trace(DVec2::new(1.9,2.5),DVec2::new(2.3,2.5),0.,0.78,0.18).unwrap();
            assert!(flat.step.is_none());
            let step = dry.walk_trace(DVec2::new(7.9,2.5),DVec2::new(8.1,2.5),0.,0.78,0.18).unwrap().step.unwrap();
            assert_eq!(step.rise,0.125);
        }
        let Transfer { header, fields } = painted.prepare_eager().unwrap();
        let mut receiver = Receiver::new(serde_json::from_str(&raw).unwrap(),header).unwrap();
        for (kind, array) in fields.iter().enumerate() {
            let chunk_size = SLICE / STRIDES[kind] * STRIDES[kind];
            for (i, part) in array.chunks(chunk_size).enumerate() {
                receiver.write(kind, i * chunk_size, part).unwrap();
            }
        }
        let (worker,_assets) = receiver.finish().unwrap();
        assert_eq!(worker.physical_walk_surface(scope).unwrap().prepared_fields(),
                   proof.prepared_fields());
    }

    #[test]
    #[ignore = "requires an authored twin.pack via TWIN_PACK_DIR"]
    fn actual_eager_packet_matches_native_mesh_roofs_lights_terrain_and_routes() {
        let (raw, original) = load_actual().expect("TWIN_PACK_DIR is required");
        let Transfer { header, fields } = original.prepare_eager().unwrap();
        let serialized = serde_json::to_string(&header).unwrap();
        let header = serde_json::from_str(&serialized).unwrap();
        let mut receiver = Receiver::new(serde_json::from_str(&raw).unwrap(),header).unwrap();
        for (kind, array) in fields.iter().enumerate() {
            let max_slice = SLICE / STRIDES[kind] * STRIDES[kind];
            for (i,part) in array.chunks(max_slice).enumerate() { receiver.write(kind,i*max_slice,part).unwrap(); }
        }
        let (copy,assets) = receiver.finish().unwrap();
        let before = original.gpu_geometry(None);
        verify_parts(&before,&assets.world);
        let night = NightGround::build(&before,&original.manifest);
        verify_parts(&night.mesh,&assets.night.mesh);
        assert_eq!((night.width,night.height,night.mapping,night.count,night.field),
                   (assets.night.width,assets.night.height,assets.night.mapping,assets.night.count,assets.night.field));
        assert_eq!(original.reflection_plane().map(|x| (x.level,x.min,x.max)),
                   assets.lake.map(|x| (x.level,x.min,x.max)));
        assert_eq!(original.terrain().prepared_fields(),copy.terrain().prepared_fields());
        assert_eq!(original.priority(),copy.priority());
        let scope = [-1400.,-1800.,1400.,1800.];
        assert_eq!(original.overlay_walk_surface(scope,&[]).prepared_fields(),
                   copy.overlay_walk_surface(scope,&[]).prepared_fields());
        for i in 0..original.manifest.buildings.len() {
            let id = i as u16;
            assert_eq!(original.overlay_building_range(id),copy.overlay_building_range(id));
            for flatten in [0.,0.25,1.] { assert_eq!(original.building_top(id,flatten),copy.building_top(id,flatten),"{i}"); }
        }
    }

    #[test]
    #[ignore = "requires an authored twin.pack via TWIN_PACK_DIR"]
    fn actual_eager_receiver_refuses_oversized_or_unfinished_upload() {
        let (raw,original) = load_actual().expect("TWIN_PACK_DIR is required");
        let Transfer { header, fields } = original.prepare_eager().unwrap();
        let mut receiver = Receiver::new(serde_json::from_str(&raw).unwrap(),header).unwrap();
        let n = (SLICE/STRIDES[0]+1)*STRIDES[0];
        let large = vec![0u8;n];
        assert!(receiver.write(0,0,&large).is_err());
        assert!(receiver.write(1,STRIDES[1],&fields[1][..STRIDES[1]]).is_err());
        assert!(receiver.finish().is_err());
    }
}
