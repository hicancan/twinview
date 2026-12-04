//! A GPU-free WASM instance in a module Worker uses precisely the native scene baker.
use super::*;
use crate::scene::prepared::{Header, Packet, STRIDES};
#[wasm_bindgen]
pub struct DetailBaker {
    scene: Scene,
}
#[wasm_bindgen]
impl DetailBaker {
    #[wasm_bindgen(constructor)]
    pub fn new(raw: &str, eager: &[u8], palette: Option<Vec<u8>>) -> Result<DetailBaker, JsValue> {
        let mut scene = Scene::new(raw, eager).map_err(err)?;
        if let Some(palette) = palette { scene.set_palette(&palette).map_err(err)?; }
        Ok(Self { scene })
    }
    pub fn set_palette(&mut self, palette: &[u8]) -> Result<(), JsValue> {
        self.scene.set_palette(palette).map_err(err)
    }
    pub fn prepare_eager(&self) -> Result<super::eager_bridge::PreparedEager, JsValue> {
        Ok(super::eager_bridge::PreparedEager(self.scene.prepare_eager().map_err(err)?))
    }
    pub fn stream_bake(&mut self, id: u32, decoded: &[u8]) -> Result<PreparedDetail, JsValue> {
        Ok(PreparedDetail { tile: self.scene.stream_packet(id as usize, decoded).map_err(err)? })
    }
    pub fn bake(&mut self, id: u32, decoded: &[u8]) -> Result<PreparedDetail, JsValue> {
        Ok(PreparedDetail {
            tile: self.scene.packet(id as usize, decoded).map_err(err)?,
        })
    }
}
#[wasm_bindgen]
pub struct PreparedDetail {
    tile: Packet,
}
#[wasm_bindgen]
impl PreparedDetail {
    pub fn header(&self) -> Result<String, JsValue> {
        serde_json::to_string(&self.tile.header).map_err(err)
    }
    pub fn take(&mut self, field: usize) -> Result<Vec<u8>, JsValue> {
        self.tile
            .fields
            .get_mut(field)
            .map(std::mem::take)
            .ok_or_else(|| err("unknown detail array"))
    }
    pub fn strides(&self) -> Vec<u32> {
        STRIDES.iter().map(|n| *n as u32).collect()
    }
}
#[wasm_bindgen]
impl Viewer {
    pub fn begin_detail(&mut self, id: u32, header: &str) -> Result<(), JsValue> {
        if self.upload.is_some() || (id as usize) >= self.scene.manifest.chunks.len() {
            return Err(err("unexpected detail start"));
        }
        let h: Header = serde_json::from_str(header).map_err(err)?;
        self.upload = Some(self.renderer.begin_upload(id as usize, h).map_err(err)?);
        Ok(())
    }
    pub fn cancel_detail(&mut self) -> Result<(), JsValue> {
        self.upload.take().ok_or_else(|| err("no pending detail"))?;
        Ok(())
    }
    pub fn evict_detail(&mut self, id: u32) -> Result<(), JsValue> {
        if self.upload.is_some() { return Err(err("cannot evict during a detail upload")); }
        self.renderer.evict_upload(&mut self.scene,id as usize).map_err(err)?;
        if let Some(walk) = self.walking.as_mut() { walk.world.refresh_support(&self.scene); }
        Ok(())
    }
    pub fn write_detail(
        &mut self,
        kind: usize,
        offset: usize,
        bytes: &[u8],
    ) -> Result<(), JsValue> {
        self.renderer
            .upload_part(
                self.upload
                    .as_mut()
                    .ok_or_else(|| err("no pending detail"))?,
                kind,
                offset,
                bytes,
            )
            .map_err(err)
    }
    pub fn finish_detail(&mut self) -> Result<(), JsValue> {
        let tile = self.upload.take().ok_or_else(|| err("no pending detail"))?;
        self.renderer
            .finish_upload(&mut self.scene, tile)
            .map_err(err)?;
        if let Some(walk) = self.walking.as_mut() {
            walk.world.refresh_support(&self.scene);
        }
        Ok(())
    }
}
