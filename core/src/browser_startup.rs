//! Cooperative browser startup. Complete the full eager upload before the first real draw.
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

const BUDGET_MS: f64 = 4.0;
pub(crate) use crate::scene::eager::SLICE;

pub(crate) struct Budget {
    performance: Option<web_sys::Performance>,
    started: f64,
}

impl Budget {
    pub(crate) fn new() -> Self {
        let performance = web_sys::window().and_then(|w| w.performance());
        let started = performance.as_ref().map_or(0., web_sys::Performance::now);
        Self { performance, started }
    }

    pub(crate) fn mark(&self, name: &str) {
        if let Some(clock) = &self.performance {
            // Older web-sys versions expose mark() behind unstable bindings,
            // although the browser method itself is standard.
            if let Ok(value) = js_sys::Reflect::get(clock.as_ref(), &JsValue::from_str("mark")) {
                if let Some(mark) = value.dyn_ref::<js_sys::Function>() {
                    let _ = mark.call1(clock.as_ref(), &JsValue::from_str(name));
                }
            }
        }
    }

    pub(crate) async fn checkpoint(&mut self) {
        let Some(clock) = self.performance.as_ref() else { return; };
        if clock.now() - self.started < BUDGET_MS { return; }
        // A timer advances the task queue. Yielding to a Promise microtask
        // alone would keep input and painting behind the original JS task.
        let task = js_sys::Promise::new(&mut |done, _| {
            let scheduled = web_sys::window().and_then(|w| {
                w.set_timeout_with_callback_and_timeout_and_arguments_0(&done, 0).ok()
            });
            if scheduled.is_none() { let _ = done.call0(&JsValue::UNDEFINED); }
        });
        let _ = JsFuture::from(task).await;
        self.started = clock.now();
    }
}
