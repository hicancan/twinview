//! Windows system gamepad adapter. All dead zones, response and timing live in input.rs.
use crate::input::InputEvent;

#[derive(Default)]
#[repr(C)]
struct Gamepad {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    lx: i16,
    ly: i16,
    rx: i16,
    ry: i16,
}
#[derive(Default)]
#[repr(C)]
struct State {
    packet: u32,
    gamepad: Gamepad,
}
#[link(name = "xinput9_1_0")]
extern "system" {
    fn XInputGetState(index: u32, state: *mut State) -> u32;
}
fn axis(raw: i16) -> f64 {
    (f64::from(raw) / if raw < 0 { 32768. } else { 32767. }).clamp(-1., 1.)
}

/// Read one Windows XInput slot. Submit the returned zero event on disconnect
/// so previously held input cannot persist. Stick click is an optional boost.
pub fn sample(index: u32) -> InputEvent {
    let mut state = State::default();
    // The ABI fills the supplied repr(C) buffer during this synchronous call.
    // This is controller input only; it never changes OS or device settings.
    let g = if index < 4 && unsafe { XInputGetState(index, &mut state) } == 0 {
        state.gamepad
    } else {
        Gamepad::default()
    };
    InputEvent::Controller {
        move_axis: [axis(g.lx), axis(g.ly)],
        look_axis: [axis(g.rx), axis(g.ry)],
        boost: g.buttons & 0x0040 != 0,
    }
}
