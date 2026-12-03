//! WASM transport for the same deterministic input recognizer used by native hosts.
use super::{err, Viewer};
use crate::input::{
    first_person_weight_from_height, InputContext, InputController, InputEvent, InputSettings,
};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct InputRecognizer(InputController);
#[wasm_bindgen]
impl InputRecognizer {
    pub fn settings(&self) -> Result<String, JsValue> {
        serde_json::to_string(&self.0.settings()).map_err(err)
    }
    pub fn configure(&mut self, settings: &str) -> Result<(), JsValue> {
        let settings: InputSettings = serde_json::from_str(settings).map_err(err)?;
        self.0.configure(settings).map_err(err)
    }
    pub fn push(&mut self, event: &str, at_ms: f64) -> Result<bool, JsValue> {
        let event: InputEvent = serde_json::from_str(event).map_err(err)?;
        Ok(self.0.push(event, at_ms))
    }
    pub fn frame(
        &mut self,
        width: f64,
        height: f64,
        bearing: f64,
        weight: f64,
        at_ms: f64,
    ) -> Result<String, JsValue> {
        let context = InputContext {
            viewport: [width, height],
            bearing,
            first_person_weight: weight,
        };
        serde_json::to_string(&self.0.frame(context, at_ms)).map_err(err)
    }
    pub fn reset(&mut self) {
        self.0.reset();
    }
    pub fn height_blend(&self, eye_m: f64, walk_at_m: f64, map_at_m: f64) -> f64 {
        first_person_weight_from_height(eye_m, walk_at_m, map_at_m)
    }
}
#[wasm_bindgen]
impl Viewer {
    pub fn input_recognizer(&self) -> InputRecognizer {
        InputRecognizer(InputController::default())
    }
}
