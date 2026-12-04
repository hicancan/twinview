#[cfg(all(target_os = "android", feature = "android-native-preview"))]
mod android;
#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(target_arch = "wasm32")]
mod browser_startup;
mod baked_light;
pub mod camera;
mod doors;
pub mod gpu;
pub mod input;
#[cfg(target_os = "windows")]
pub mod input_xinput;
pub mod look;
mod night;
pub mod overlay;
pub mod quality;
mod overlay_gpu;
mod roof;
pub mod room_schedule;
pub mod scene;
mod solar;
pub mod terrain;
pub mod visibility;
pub mod walk;
pub fn orbit(seconds: f32, w: u32, h: u32) -> scene::Camera {
    let a = seconds * std::f32::consts::TAU / 30.;
    let target = glam::Vec3::new(-40., -545., 8.);
    scene::Camera::looking(
        target + glam::Vec3::new(a.sin() * 160., -a.cos() * 160., 105.),
        target,
        w,
        h,
    )
}
