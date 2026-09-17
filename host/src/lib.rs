//! Interface for the host environment, for APIs like "create window" or "play sound".
//! Implemented using SDL or web technologies.

#![cfg_attr(target_family = "wasm", feature(stdarch_wasm_atomic_wait))]

use std::sync::LazyLock;

pub mod fs;
#[cfg(not(target_family = "wasm"))]
mod sdl;
mod single_thread;
#[cfg(not(target_family = "wasm"))]
pub use sdl::*;
pub use single_thread::SingleThreader;

#[cfg(target_family = "wasm")]
mod wasm;
#[cfg(target_family = "wasm")]
pub use wasm::*;

static HOST: LazyLock<Host> = LazyLock::new(Host::new);

#[derive(Clone, Copy)]
pub struct AudioSpec {
    pub sample_rate: u32,
    pub channels: u32,
}

bitflags::bitflags! {
    #[derive(Debug, Default, Clone, Copy, Eq, PartialEq)]
    pub struct MouseButton: u16 {
        const Left = 1 << 0;
        const Middle = 1 << 1;
        const Right = 1 << 2;
    }
}

pub struct MouseMessage {
    pub x: u32,
    pub y: u32,
    /// In a click, which button triggered the click.
    pub button: MouseButton,
    /// Bitfield, which buttons are pressed.
    pub buttons: MouseButton,
}

/// A key press/release, described the way DOS-era Windows apps expect: by
/// PC/AT scan code (what DirectInput calls DIK_*) plus virtual key code.
pub struct KeyMessage {
    /// PC "set 1" scan code, without the 0xe0 prefix of extended keys.
    pub scancode: u8,
    /// Windows VK_* code. Uses the side-specific code (VK_RSHIFT, not VK_SHIFT)
    /// where one exists; user32 widens it for window messages.
    pub vkey: u8,
    /// Key from the extended (0xe0-prefixed) part of the keyboard: arrows,
    /// right ctrl/alt, keypad enter. Distinguishes e.g. arrow up from keypad 8,
    /// which share scan code 0x48.
    pub extended: bool,
    /// Event produced by auto-repeat rather than a fresh press.
    pub repeat: bool,
}

bitflags::bitflags! {
    /// Gamepad buttons, named by position like SDL does: `South` is the
    /// bottom face button (A on an Xbox controller).
    #[derive(Debug, Default, Clone, Copy, Eq, PartialEq)]
    pub struct GamepadButton: u32 {
        const South = 1 << 0;
        const East = 1 << 1;
        const West = 1 << 2;
        const North = 1 << 3;
        const Back = 1 << 4;
        const Guide = 1 << 5;
        const Start = 1 << 6;
        const LeftStick = 1 << 7;
        const RightStick = 1 << 8;
        const LeftShoulder = 1 << 9;
        const RightShoulder = 1 << 10;
        const DpadUp = 1 << 11;
        const DpadDown = 1 << 12;
        const DpadLeft = 1 << 13;
        const DpadRight = 1 << 14;
    }
}

/// A snapshot of a connected gamepad, laid out like an Xbox controller.
#[derive(Debug, Default, Clone, Copy)]
pub struct GamepadState {
    /// Stick positions, -32768..=32767 with right and down positive.
    pub left_stick: (i16, i16),
    pub right_stick: (i16, i16),
    /// Trigger positions, 0 (released) ..= 32767.
    pub left_trigger: i16,
    pub right_trigger: i16,
    pub buttons: GamepadButton,
}

pub enum Message {
    #[cfg(not(target_family = "wasm"))] // no "quit" menu on web
    Quit,
    #[cfg(not(target_family = "wasm"))] // no paint on web, browser does painting
    Paint,
    MouseDown(MouseMessage),
    MouseUp(MouseMessage),
    MouseMove(MouseMessage),
    KeyDown(KeyMessage),
    KeyUp(KeyMessage),
}

/// Which winapi calls to trace, in the syntax `trace::init` parses.
#[cfg(not(target_family = "wasm"))]
pub fn trace_spec() -> String {
    std::env::var("THESEUS_TRACE").unwrap_or_default()
}

/// The web build has no environment to read a spec from, so the page sets one
/// with `set_trace` before starting the program. Tracing every call is slow
/// enough to change how a program behaves, so it is off unless asked for.
#[cfg(target_family = "wasm")]
static TRACE_SPEC: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

#[cfg(target_family = "wasm")]
pub fn trace_spec() -> String {
    TRACE_SPEC.lock().unwrap().clone()
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn set_trace(spec: &str) {
    *TRACE_SPEC.lock().unwrap() = spec.to_string();
}

/// Command-line arguments for the emulated program, excluding the program name.
#[cfg(not(target_family = "wasm"))]
pub fn args() -> Vec<String> {
    std::env::args().skip(1).collect()
}

#[cfg(target_family = "wasm")]
pub fn args() -> Vec<String> {
    Vec::new()
}

pub fn init() {
    logger::init();
    LazyLock::force(&HOST);
}

pub fn host() -> &'static Host {
    &*HOST
}
