#[cfg(target_os = "android")]
mod file_range;
#[cfg(target_os = "android")]
mod surface;
#[cfg(target_os = "android")]
mod window;
#[cfg(any(target_os = "android", test))]
mod input_timeline;
#[cfg(any(target_os = "android", test))]
mod walking;

uniffi::setup_scaffolding!();
