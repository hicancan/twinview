//! A verified eager packet travels from the CPU Worker to the render host.
use super::*;
use crate::scene::eager;
#[wasm_bindgen]
pub struct PreparedEager(pub(super) eager::Transfer);
#[wasm_bindgen]
impl PreparedEager {
    pub fn header(&self) -> Result<String,JsValue> {
        serde_json::to_string(&self.0.header).map_err(err)
    }
    pub fn take(&mut self, kind: usize) -> Result<Vec<u8>,JsValue> {
        self.0.fields.get_mut(kind).map(std::mem::take).ok_or_else(|| err("unknown eager field"))
    }
    pub fn strides(&self) -> Vec<u32> {
        eager::STRIDES.iter().map(|n| *n as u32).collect()
    }
}

#[wasm_bindgen]
pub struct EagerReceiver(eager::Receiver);
#[wasm_bindgen]
impl EagerReceiver {
    #[wasm_bindgen(constructor)]
    pub fn new(raw: &str, header: &str) -> Result<Self,JsValue> {
        let manifest = serde_json::from_str(raw).map_err(err)?;
        let header = serde_json::from_str(header).map_err(err)?;
        Ok(Self(eager::Receiver::new(manifest,header).map_err(err)?))
    }
    pub fn write(&mut self, kind: usize, offset: usize, data: &[u8]) -> Result<(),JsValue> {
        self.0.write(kind,offset,data).map_err(err)
    }
}

impl EagerReceiver {
    pub(super) fn finish(self) -> Result<(Scene,eager::Assets),JsValue> { self.0.finish().map_err(err) }
}
