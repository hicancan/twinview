//! A detail batch is invisible until buffers, picking and support are installed together.
//! A single call cannot upload more than a bounded slice even for a very large tile.
use super::*;
use crate::scene::prepared::{Header, Receiving, STRIDES};
pub(crate) struct Pending {
    id: usize,
    data: Receiving,
    buffers: [w::Buffer; 3],
}
impl Renderer {
    pub(crate) fn evict_upload(&mut self, scene: &mut Scene, id: usize) -> Result<()> {
        anyhow::ensure!(self.detail.contains_key(&id), "tile not resident");
        scene.evict_packet(id)?;
        // Drop CPU pick/geometry and GPU buffers together while restoring the
        // coarse flag. The next submitted frame can never draw neither.
        self.detail.remove(&id);
        self.refresh_flags(scene);
        self.refresh_routes(scene, true);
        Ok(())
    }
    pub(crate) fn begin_upload(&self, id: usize, h: Header) -> Result<Pending> {
        anyhow::ensure!(!self.detail.contains_key(&id), "chunk already loaded");
        let data = Receiving::new(h)?;
        let buffers = std::array::from_fn(|i| {
            self.device.create_buffer(&w::BufferDescriptor {
                label: Some(["stream vertices", "stream indices", "stream crowns"][i]),
                size: (data.header.lengths[i] as u64).max(4),
                usage: (if i == 1 {
                    w::BufferUsages::INDEX
                } else {
                    w::BufferUsages::VERTEX
                }) | w::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        Ok(Pending { id, data, buffers })
    }
    pub(crate) fn upload_part(
        &self,
        tile: &mut Pending,
        kind: usize,
        offset: usize,
        b: &[u8],
    ) -> Result<()> {
        anyhow::ensure!(b.len() <= 1024 * 1024, "upload exceeds one slice");
        tile.data.write(kind, offset, b)?;
        if kind < 3 && !b.is_empty() {
            self.queue
                .write_buffer(&tile.buffers[kind], offset as u64, b);
        }
        Ok(())
    }
    pub(crate) fn finish_upload(&mut self, scene: &mut Scene, tile: Pending) -> Result<()> {
        let Pending {
            id,
            data,
            buffers: [vertex, index, crown],
        } = tile;
        anyhow::ensure!(
            data.received == data.header.lengths,
            "incomplete detail tile"
        );
        let count = (data.received[1] / STRIDES[1]) as u32;
        let crown = (data.received[2] > 0).then_some(crown);
        scene.commit_packet(id, data.header, data.support)?;
        self.detail.insert(
            id,
            Batch {
                geometry: data.geometry,
                vertex,
                index,
                count,
                crown,
            },
        );
        self.refresh_flags(scene);
        self.refresh_routes(scene, true);
        Ok(())
    }
}
