//! Implementation of host interfaces using SDL.

use std::{ffi::CString, mem::MaybeUninit};

use sdl3_sys as sdl;

use crate::{self as host, SingleThreader};

fn check(res: bool) {
    if !res {
        let err = sdl::error::SDL_GetError();
        panic!(
            "SDL error: {}",
            unsafe { std::ffi::CStr::from_ptr(err) }.to_string_lossy()
        );
    }
}

fn check_ptr<T>(t: *mut T) -> *mut T {
    check(!t.is_null());
    t
}

/// A gamepad SDL has opened, and its instance id.
type OpenGamepad = (sdl::joystick::SDL_JoystickID, *mut sdl::gamepad::SDL_Gamepad);

pub struct MainThread {
    headless: bool,
    /// Mouse buttons currently held. Button events carry no mask of their own,
    /// so it is tracked as they arrive.
    buttons: std::cell::Cell<host::MouseButton>,
    /// Windows are this many times the size the program asks for
    /// (THESEUS_WINDOW_SCALE). Whatever a window's size, mouse positions are
    /// mapped back to the program's (see `to_program`), so it never knows.
    window_scale: u32,
    /// THESEUS_WINDOW_SIZE=<width>x<height>: windows open at this size (in
    /// points) instead, whatever size the program asks for.
    window_size: Option<(u32, u32)>,
    /// THESEUS_FULLSCREEN=1: windows cover the screen.
    fullscreen: bool,
    /// Gamepads opened so far, by instance id. None until a program first
    /// asks about gamepads.
    gamepads: std::cell::RefCell<Option<Vec<OpenGamepad>>>,
}

/// The size of the (single) window's contents as the program sees them. The
/// window shows them scaled to fit, centered, so it can be any size.
static PROGRAM_SIZE: [std::sync::atomic::AtomicU32; 2] =
    [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)];

fn program_size() -> (u32, u32) {
    use std::sync::atomic::Ordering::Relaxed;
    (PROGRAM_SIZE[0].load(Relaxed), PROGRAM_SIZE[1].load(Relaxed))
}

fn set_program_size(width: u32, height: u32) {
    use std::sync::atomic::Ordering::Relaxed;
    PROGRAM_SIZE[0].store(width, Relaxed);
    PROGRAM_SIZE[1].store(height, Relaxed);
}

/// Where contents of `program` size go in an `outer`-sized area, scaled to
/// fit and centered: (x, y, width, height).
pub fn fit_rect(outer: (u32, u32), program: (u32, u32)) -> (f32, f32, f32, f32) {
    let (ow, oh) = (outer.0 as f32, outer.1 as f32);
    let (pw, ph) = (program.0.max(1) as f32, program.1.max(1) as f32);
    let scale = f32::min(ow / pw, oh / ph);
    let (w, h) = (pw * scale, ph * scale);
    ((ow - w) / 2.0, (oh - h) / 2.0, w, h)
}

/// A mouse position in a window, in the program's coordinates.
fn to_program(window_id: sdl::video::SDL_WindowID, x: f32, y: f32) -> (u32, u32) {
    let program = program_size();
    let (mut ww, mut wh) = (0, 0);
    unsafe {
        let window = sdl::video::SDL_GetWindowFromID(window_id);
        if window.is_null() || !sdl::video::SDL_GetWindowSize(window, &mut ww, &mut wh) {
            return (x as u32, y as u32);
        }
    }
    if program.0 == 0 || ww <= 0 || wh <= 0 {
        return (x as u32, y as u32);
    }
    let (ox, oy, w, h) = fit_rect((ww as u32, wh as u32), program);
    let px = ((x - ox) * program.0 as f32 / w).clamp(0.0, (program.0 - 1) as f32);
    let py = ((y - oy) * program.1 as f32 / h).clamp(0.0, (program.1 - 1) as f32);
    (px as u32, py as u32)
}

pub struct Host {
    pub main_thread: SingleThreader<MainThread>,
}

impl Host {
    pub fn new() -> Self {
        let headless = std::env::var("THESEUS_HEADLESS").unwrap_or_default() != "";
        Self {
            main_thread: SingleThreader::new(MainThread::new(headless)),
        }
    }
}

fn mouse_buttons_from_sdl(state: sdl::mouse::SDL_MouseButtonFlags) -> host::MouseButton {
    let mut buttons = host::MouseButton::empty();
    if state.0 & sdl::mouse::SDL_BUTTON_LMASK.0 != 0 {
        buttons.insert(host::MouseButton::Left);
    }
    if state.0 & sdl::mouse::SDL_BUTTON_MMASK.0 != 0 {
        buttons.insert(host::MouseButton::Middle);
    }
    if state.0 & sdl::mouse::SDL_BUTTON_RMASK.0 != 0 {
        buttons.insert(host::MouseButton::Right);
    }
    buttons
}

/// SDL scan code -> (PC set-1 scan code, Windows VK_*, extended key).
///
/// SDL scan codes are USB HID usages, while Windows apps (and DirectInput's
/// DIK_* constants) speak PC/AT set 1, so the two need an explicit table.
/// Keys with no PC/AT equivalent are simply absent.
#[rustfmt::skip]
const KEY_MAP: &[(sdl::scancode::SDL_Scancode, u8, u8, bool)] = {
    use sdl::scancode::SDL_Scancode as SC;
    &[
        (SC::ESCAPE, 0x01, 0x1b, false),
        (SC::_1, 0x02, b'1', false),
        (SC::_2, 0x03, b'2', false),
        (SC::_3, 0x04, b'3', false),
        (SC::_4, 0x05, b'4', false),
        (SC::_5, 0x06, b'5', false),
        (SC::_6, 0x07, b'6', false),
        (SC::_7, 0x08, b'7', false),
        (SC::_8, 0x09, b'8', false),
        (SC::_9, 0x0a, b'9', false),
        (SC::_0, 0x0b, b'0', false),
        (SC::MINUS, 0x0c, 0xbd, false),        // VK_OEM_MINUS
        (SC::EQUALS, 0x0d, 0xbb, false),       // VK_OEM_PLUS
        (SC::BACKSPACE, 0x0e, 0x08, false),
        (SC::TAB, 0x0f, 0x09, false),
        (SC::Q, 0x10, b'Q', false),
        (SC::W, 0x11, b'W', false),
        (SC::E, 0x12, b'E', false),
        (SC::R, 0x13, b'R', false),
        (SC::T, 0x14, b'T', false),
        (SC::Y, 0x15, b'Y', false),
        (SC::U, 0x16, b'U', false),
        (SC::I, 0x17, b'I', false),
        (SC::O, 0x18, b'O', false),
        (SC::P, 0x19, b'P', false),
        (SC::LEFTBRACKET, 0x1a, 0xdb, false),  // VK_OEM_4
        (SC::RIGHTBRACKET, 0x1b, 0xdd, false), // VK_OEM_6
        (SC::RETURN, 0x1c, 0x0d, false),
        (SC::LCTRL, 0x1d, 0xa2, false),        // VK_LCONTROL
        (SC::A, 0x1e, b'A', false),
        (SC::S, 0x1f, b'S', false),
        (SC::D, 0x20, b'D', false),
        (SC::F, 0x21, b'F', false),
        (SC::G, 0x22, b'G', false),
        (SC::H, 0x23, b'H', false),
        (SC::J, 0x24, b'J', false),
        (SC::K, 0x25, b'K', false),
        (SC::L, 0x26, b'L', false),
        (SC::SEMICOLON, 0x27, 0xba, false),    // VK_OEM_1
        (SC::APOSTROPHE, 0x28, 0xde, false),   // VK_OEM_7
        (SC::GRAVE, 0x29, 0xc0, false),        // VK_OEM_3
        (SC::LSHIFT, 0x2a, 0xa0, false),       // VK_LSHIFT
        (SC::BACKSLASH, 0x2b, 0xdc, false),    // VK_OEM_5
        (SC::Z, 0x2c, b'Z', false),
        (SC::X, 0x2d, b'X', false),
        (SC::C, 0x2e, b'C', false),
        (SC::V, 0x2f, b'V', false),
        (SC::B, 0x30, b'B', false),
        (SC::N, 0x31, b'N', false),
        (SC::M, 0x32, b'M', false),
        (SC::COMMA, 0x33, 0xbc, false),        // VK_OEM_COMMA
        (SC::PERIOD, 0x34, 0xbe, false),       // VK_OEM_PERIOD
        (SC::SLASH, 0x35, 0xbf, false),        // VK_OEM_2
        (SC::RSHIFT, 0x36, 0xa1, false),       // VK_RSHIFT
        (SC::KP_MULTIPLY, 0x37, 0x6a, false),  // VK_MULTIPLY
        (SC::LALT, 0x38, 0xa4, false),         // VK_LMENU
        (SC::SPACE, 0x39, 0x20, false),
        (SC::CAPSLOCK, 0x3a, 0x14, false),
        (SC::F1, 0x3b, 0x70, false),
        (SC::F2, 0x3c, 0x71, false),
        (SC::F3, 0x3d, 0x72, false),
        (SC::F4, 0x3e, 0x73, false),
        (SC::F5, 0x3f, 0x74, false),
        (SC::F6, 0x40, 0x75, false),
        (SC::F7, 0x41, 0x76, false),
        (SC::F8, 0x42, 0x77, false),
        (SC::F9, 0x43, 0x78, false),
        (SC::F10, 0x44, 0x79, false),
        (SC::NUMLOCKCLEAR, 0x45, 0x90, false),
        (SC::SCROLLLOCK, 0x46, 0x91, false),
        (SC::KP_7, 0x47, 0x67, false),
        (SC::KP_8, 0x48, 0x68, false),
        (SC::KP_9, 0x49, 0x69, false),
        (SC::KP_MINUS, 0x4a, 0x6d, false),
        (SC::KP_4, 0x4b, 0x64, false),
        (SC::KP_5, 0x4c, 0x65, false),
        (SC::KP_6, 0x4d, 0x66, false),
        (SC::KP_PLUS, 0x4e, 0x6b, false),
        (SC::KP_1, 0x4f, 0x61, false),
        (SC::KP_2, 0x50, 0x62, false),
        (SC::KP_3, 0x51, 0x63, false),
        (SC::KP_0, 0x52, 0x60, false),
        (SC::KP_PERIOD, 0x53, 0x6e, false),
        (SC::F11, 0x57, 0x7a, false),
        (SC::F12, 0x58, 0x7b, false),
        // Extended keys: same scan code as their non-extended twin, but
        // prefixed with 0xe0 on the wire.
        (SC::KP_ENTER, 0x1c, 0x0d, true),
        (SC::RCTRL, 0x1d, 0xa3, true),         // VK_RCONTROL
        (SC::KP_DIVIDE, 0x35, 0x6f, true),     // VK_DIVIDE
        (SC::RALT, 0x38, 0xa5, true),          // VK_RMENU
        (SC::HOME, 0x47, 0x24, true),
        (SC::UP, 0x48, 0x26, true),
        (SC::PAGEUP, 0x49, 0x21, true),
        (SC::LEFT, 0x4b, 0x25, true),
        (SC::RIGHT, 0x4d, 0x27, true),
        (SC::END, 0x4f, 0x23, true),
        (SC::DOWN, 0x50, 0x28, true),
        (SC::PAGEDOWN, 0x51, 0x22, true),
        (SC::INSERT, 0x52, 0x2d, true),
        (SC::DELETE, 0x53, 0x2e, true),
        (SC::LGUI, 0x5b, 0x5b, true),          // VK_LWIN
        (SC::RGUI, 0x5c, 0x5c, true),          // VK_RWIN
        (SC::APPLICATION, 0x5d, 0x5d, true),   // VK_APPS
    ]
};

fn key_from_sdl(event: &sdl::events::SDL_KeyboardEvent) -> Option<host::KeyMessage> {
    let &(_, scancode, vkey, extended) = KEY_MAP.iter().find(|key| key.0 == event.scancode)?;
    Some(host::KeyMessage {
        scancode,
        vkey,
        extended,
        repeat: event.repeat,
    })
}

impl MainThread {
    fn msg_from_event(&self, event: &sdl::events::SDL_Event) -> Option<host::Message> {
        unsafe {
            use sdl::events::SDL_EventType;
            let typ: sdl::events::SDL_EventType = std::mem::transmute(event.r#type);
            match typ {
                SDL_EventType::WINDOW_EXPOSED => return Some(host::Message::Paint),
                SDL_EventType::MOUSE_MOTION => {
                    let event = &event.motion;
                    // Motion events do carry the mask, so resync from them.
                    self.buttons.set(mouse_buttons_from_sdl(event.state));
                    let (x, y) = to_program(event.windowID, event.x, event.y);
                    return Some(host::Message::MouseMove(host::MouseMessage {
                        x,
                        y,
                        button: host::MouseButton::empty(),
                        buttons: mouse_buttons_from_sdl(event.state),
                    }));
                }
                SDL_EventType::MOUSE_BUTTON_DOWN | SDL_EventType::MOUSE_BUTTON_UP => {
                    let event = &event.button;
                    let button = match event.button as _ {
                        sdl::mouse::SDL_BUTTON_LEFT => host::MouseButton::Left,
                        sdl::mouse::SDL_BUTTON_MIDDLE => host::MouseButton::Middle,
                        sdl::mouse::SDL_BUTTON_RIGHT => host::MouseButton::Right,
                        _ => return None,
                    };
                    // `buttons` has to be the state right after this event: a
                    // release that reported its button as still held would leave
                    // it stuck down. Button events carry no mask, and the live
                    // state is the state now rather than when the event happened,
                    // so track it as events arrive.
                    let mut buttons = self.buttons.get();
                    if typ == SDL_EventType::MOUSE_BUTTON_DOWN {
                        buttons.insert(button);
                    } else {
                        buttons.remove(button);
                    }
                    self.buttons.set(buttons);
                    let (x, y) = to_program(event.windowID, event.x, event.y);
                    let message = host::MouseMessage {
                        x,
                        y,
                        button,
                        buttons,
                    };
                    if typ == SDL_EventType::MOUSE_BUTTON_DOWN {
                        return Some(host::Message::MouseDown(message));
                    } else {
                        return Some(host::Message::MouseUp(message));
                    }
                }
                SDL_EventType::KEY_DOWN | SDL_EventType::KEY_UP => {
                    let key = key_from_sdl(&event.key)?;
                    if typ == SDL_EventType::KEY_DOWN {
                        return Some(host::Message::KeyDown(key));
                    } else {
                        return Some(host::Message::KeyUp(key));
                    }
                }
                SDL_EventType::QUIT => {
                    return Some(host::Message::Quit);
                }
                _ => {}
            }
            //log::warn!("todo: handle sdl event: {:#x?}", typ);
        }
        None
    }
}

impl MainThread {
    fn new(headless: bool) -> Self {
        unsafe {
            check(sdl::hints::SDL_SetHint(
                sdl::hints::SDL_HINT_NO_SIGNAL_HANDLERS,
                c"1".as_ptr(),
            ));
            check(sdl::hints::SDL_SetHint(
                sdl::hints::SDL_HINT_RENDER_VSYNC,
                c"1".as_ptr(),
            ));
            check(sdl::init::SDL_Init(if headless {
                sdl::init::SDL_INIT_EVENTS
            } else {
                sdl::init::SDL_INIT_VIDEO
            }));
        }
        let window_scale = std::env::var("THESEUS_WINDOW_SCALE")
            .ok()
            .and_then(|s| s.parse().ok())
            .map_or(1, |scale: u32| scale.clamp(1, 8));
        let window_size = std::env::var("THESEUS_WINDOW_SIZE").ok().and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
        });
        let fullscreen = std::env::var("THESEUS_FULLSCREEN").is_ok_and(|v| !v.is_empty() && v != "0");
        Self {
            headless,
            buttons: Default::default(),
            window_scale,
            window_size,
            fullscreen,
            gamepads: Default::default(),
        }
    }

    pub fn poll(&self) -> Option<host::Message> {
        let event = unsafe {
            let mut event = MaybeUninit::uninit();
            if !sdl::events::SDL_PollEvent(event.as_mut_ptr()) {
                return None;
            };
            event.assume_init()
        };
        let msg = self.msg_from_event(&event)?;
        Some(msg)
    }

    pub fn wait(&self) -> host::Message {
        loop {
            let event = unsafe {
                let mut event = MaybeUninit::uninit();
                if !sdl::events::SDL_WaitEvent(event.as_mut_ptr()) {
                    panic!();
                };
                event.assume_init()
            };
            if let Some(msg) = self.msg_from_event(&event) {
                return msg;
            }
        }
    }
}

/// SDL gamepad button -> host button.
const GAMEPAD_BUTTONS: &[(sdl::gamepad::SDL_GamepadButton, host::GamepadButton)] = {
    use host::GamepadButton as B;
    use sdl::gamepad::SDL_GamepadButton as SB;
    &[
        (SB::SOUTH, B::South),
        (SB::EAST, B::East),
        (SB::WEST, B::West),
        (SB::NORTH, B::North),
        (SB::BACK, B::Back),
        (SB::GUIDE, B::Guide),
        (SB::START, B::Start),
        (SB::LEFT_STICK, B::LeftStick),
        (SB::RIGHT_STICK, B::RightStick),
        (SB::LEFT_SHOULDER, B::LeftShoulder),
        (SB::RIGHT_SHOULDER, B::RightShoulder),
        (SB::DPAD_UP, B::DpadUp),
        (SB::DPAD_DOWN, B::DpadDown),
        (SB::DPAD_LEFT, B::DpadLeft),
        (SB::DPAD_RIGHT, B::DpadRight),
    ]
};

impl MainThread {
    /// The index-th connected gamepad, opened on first use. Gamepads keep
    /// their index while earlier ones stay connected.
    fn open_gamepad(&self, index: usize) -> Option<*mut sdl::gamepad::SDL_Gamepad> {
        use sdl::gamepad::*;
        let mut gamepads = self.gamepads.borrow_mut();
        let gamepads = gamepads.get_or_insert_with(|| {
            // Initialized here rather than up front, like audio: most programs
            // never ask about gamepads.
            if !unsafe { sdl::init::SDL_InitSubSystem(sdl::init::SDL_INIT_GAMEPAD) } {
                let err = unsafe { std::ffi::CStr::from_ptr(sdl::error::SDL_GetError()) };
                log::warn!("no gamepads: {}", err.to_string_lossy());
            }
            Vec::new()
        });
        let ids = unsafe {
            let mut count = 0;
            let ids = SDL_GetGamepads(&mut count);
            if ids.is_null() {
                return None;
            }
            let list = std::slice::from_raw_parts(ids, count as usize).to_vec();
            sdl::stdinc::SDL_free(ids.cast());
            list
        };
        gamepads.retain(|&(id, gamepad)| {
            let connected = ids.contains(&id);
            if !connected {
                unsafe { SDL_CloseGamepad(gamepad) };
            }
            connected
        });
        let id = *ids.get(index)?;
        if let Some(&(_, gamepad)) = gamepads.iter().find(|(i, _)| *i == id) {
            return Some(gamepad);
        }
        let gamepad = unsafe { SDL_OpenGamepad(id) };
        if gamepad.is_null() {
            let err = unsafe { std::ffi::CStr::from_ptr(sdl::error::SDL_GetError()) };
            log::warn!("opening gamepad: {}", err.to_string_lossy());
            return None;
        }
        gamepads.push((id, gamepad));
        Some(gamepad)
    }

    pub fn gamepad_name(&self, index: usize) -> Option<String> {
        let gamepad = self.open_gamepad(index)?;
        let name = unsafe { sdl::gamepad::SDL_GetGamepadName(gamepad) };
        if name.is_null() {
            return Some(String::new());
        }
        Some(
            unsafe { std::ffi::CStr::from_ptr(name) }
                .to_string_lossy()
                .into_owned(),
        )
    }

    /// The gamepad's state as of the last time events were pumped.
    pub fn gamepad(&self, index: usize) -> Option<host::GamepadState> {
        use sdl::gamepad::{SDL_GamepadAxis as Axis, SDL_GetGamepadAxis, SDL_GetGamepadButton};
        let gamepad = self.open_gamepad(index)?;
        unsafe {
            let axis = |axis| SDL_GetGamepadAxis(gamepad, axis);
            let mut buttons = host::GamepadButton::empty();
            for &(button, flag) in GAMEPAD_BUTTONS {
                if SDL_GetGamepadButton(gamepad, button) {
                    buttons |= flag;
                }
            }
            Some(host::GamepadState {
                left_stick: (axis(Axis::LEFTX), axis(Axis::LEFTY)),
                right_stick: (axis(Axis::RIGHTX), axis(Axis::RIGHTY)),
                left_trigger: axis(Axis::LEFT_TRIGGER),
                right_trigger: axis(Axis::RIGHT_TRIGGER),
                buttons,
            })
        }
    }
}

pub struct Surface {
    /// null when running in headless mode
    texture: *mut sdl::render::SDL_Texture,
}

impl Surface {
    /// pixels are RGBA in memory
    pub fn set_pixels(&mut self, pixels: &[u8], stride: u32) {
        if self.texture.is_null() {
            return;
        }
        unsafe {
            check(sdl::render::SDL_UpdateTexture(
                self.texture,
                std::ptr::null(),
                pixels.as_ptr() as *const _,
                stride as i32,
            ));
        }
    }
}

pub struct Window {
    /// null when running in headless mode
    window: *mut sdl::video::SDL_Window,
    /// null when running in headless mode
    renderer: *mut sdl::render::SDL_Renderer,
    /// See `MainThread::window_scale`.
    scale: u32,
    /// The window's size was chosen by the user (`MainThread::window_size`,
    /// `fullscreen`), so the program resizing it only changes what is fitted in.
    fixed_size: bool,
    /// A Metal view over the window for drawing to it with the GPU directly
    /// (see `metal_layer`), once asked for.
    metal_view: sdl::metal::SDL_MetalView,
    /// With THESEUS_SHOW_FPS, the title the program gave the window, which
    /// gets the frames presented in the last second appended.
    fps_title: Option<CString>,
    frames: u32,
    frames_since: u64,
}

impl Window {
    pub fn create_surface(&mut self, width: u32, height: u32) -> Surface {
        if self.window.is_null() {
            return Surface {
                texture: std::ptr::null_mut(),
            };
        }
        unsafe {
            let texture = check_ptr(sdl::render::SDL_CreateTexture(
                self.renderer,
                // this means RGBA in memory order
                sdl::pixels::SDL_PIXELFORMAT_ABGR8888,
                sdl::render::SDL_TEXTUREACCESS_TARGET,
                width as i32,
                height as i32,
            ));
            Surface { texture }
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        set_program_size(width, height);
        if self.window.is_null() {
            return;
        }
        unsafe {
            check(sdl::render::SDL_SetRenderLogicalPresentation(
                self.renderer,
                width as i32,
                height as i32,
                sdl::render::SDL_RendererLogicalPresentation::LETTERBOX,
            ));
            if !self.fixed_size {
                check(sdl::video::SDL_SetWindowSize(
                    self.window,
                    (width * self.scale) as i32,
                    (height * self.scale) as i32,
                ));
            }
        }
    }

    /// The window's size in pixels (0x0 when headless).
    pub fn pixel_size(&self) -> (u32, u32) {
        if self.window.is_null() {
            return (0, 0);
        }
        let (mut w, mut h) = (0, 0);
        unsafe {
            sdl::video::SDL_GetWindowSizeInPixels(self.window, &mut w, &mut h);
        }
        (w.max(0) as u32, h.max(0) as u32)
    }

    /// A `CAMetalLayer` covering the window, for a GPU API to present to.
    /// From then on the window shows what is presented there, not `render`.
    /// None when headless or not on macOS.
    pub fn metal_layer(&mut self) -> Option<*mut std::ffi::c_void> {
        if self.window.is_null() || !cfg!(target_os = "macos") {
            return None;
        }
        unsafe {
            if self.metal_view.is_null() {
                // Added over the renderer's own view, which is left in place
                // (surfaces made by `create_surface` belong to it).
                self.metal_view = sdl::metal::SDL_Metal_CreateView(self.window);
                if self.metal_view.is_null() {
                    return None;
                }
            }
            let layer = sdl::metal::SDL_Metal_GetLayer(self.metal_view);
            (!layer.is_null()).then_some(layer)
        }
    }

    pub fn render(&mut self, surface: &mut Surface) {
        if self.window.is_null() {
            return;
        }
        unsafe {
            // For debugging, can verify that the flip covers the entire canvas by starting with red:
            // check(sdl::render::SDL_SetRenderDrawColor(
            //     self.renderer,
            //     255,
            //     0,
            //     0,
            //     255,
            // ));
            // check(sdl::render::SDL_RenderClear(self.renderer));

            // Black bars where the window's shape differs from the program's.
            check(sdl::render::SDL_SetRenderDrawColor(self.renderer, 0, 0, 0, 255));
            check(sdl::render::SDL_RenderClear(self.renderer));
            // Ignore any alpha in the input when doing the final render copy.
            check(sdl::render::SDL_SetTextureBlendMode(
                surface.texture,
                sdl::blendmode::SDL_BlendMode::NONE,
            ));
            check(sdl::render::SDL_RenderTexture(
                self.renderer,
                surface.texture,
                std::ptr::null(),
                std::ptr::null(),
            ));
            check(sdl::render::SDL_RenderPresent(self.renderer));
        }
        self.frame_presented();
    }

    /// Count a frame for THESEUS_SHOW_FPS; `render` does this itself, so only
    /// frames presented some other way (see `metal_layer`) need it.
    pub fn frame_presented(&mut self) {
        let Some(title) = &self.fps_title else {
            return;
        };
        self.frames += 1;
        let now = unsafe { sdl::timer::SDL_GetTicks() };
        let elapsed = now.saturating_sub(self.frames_since);
        if elapsed < 1000 {
            return;
        }
        let fps = self.frames as f64 * 1000.0 / elapsed as f64;
        let text = format!("{} — {fps:.0} fps", title.to_string_lossy());
        unsafe {
            sdl::video::SDL_SetWindowTitle(self.window, CString::new(text).unwrap().as_ptr());
        }
        self.frames = 0;
        self.frames_since = now;
    }
}

impl MainThread {
    pub fn create_window(&self, title: &str, width: u32, height: u32) -> Window {
        set_program_size(width, height);
        let fixed_size = self.window_size.is_some() || self.fullscreen;
        if self.headless {
            return Window {
                window: std::ptr::null_mut(),
                renderer: std::ptr::null_mut(),
                scale: self.window_scale,
                fixed_size,
                metal_view: std::ptr::null_mut(),
                fps_title: None,
                frames: 0,
                frames_since: 0,
            };
        }
        let (window_width, window_height) = self
            .window_size
            .unwrap_or((width * self.window_scale, height * self.window_scale));
        unsafe {
            let window = sdl::video::SDL_CreateWindow(
                CString::new(title).unwrap().as_ptr(),
                window_width as i32,
                window_height as i32,
                sdl::video::SDL_WindowFlags::HIGH_PIXEL_DENSITY
                    | sdl::video::SDL_WindowFlags::RESIZABLE,
            );
            if self.fullscreen {
                // Borderless, at the desktop's resolution and refresh rate.
                check(sdl::video::SDL_SetWindowFullscreen(window, true));
            }
            let renderer = sdl::render::SDL_CreateRenderer(window, std::ptr::null());
            check(sdl::render::SDL_RenderClear(renderer));
            // Whole pixels, even when the window isn't a whole multiple of
            // the program's size.
            check(sdl::render::SDL_SetDefaultTextureScaleMode(
                renderer,
                sdl::surface::SDL_ScaleMode::PIXELART,
            ));
            check(sdl::render::SDL_SetRenderLogicalPresentation(
                renderer,
                width as i32,
                height as i32,
                sdl::render::SDL_RendererLogicalPresentation::LETTERBOX,
            ));
            let show_fps = std::env::var("THESEUS_SHOW_FPS").is_ok_and(|v| !v.is_empty());
            Window {
                window,
                renderer,
                scale: self.window_scale,
                fixed_size,
                metal_view: std::ptr::null_mut(),
                fps_title: show_fps.then(|| CString::new(title).unwrap()),
                frames: 0,
                frames_since: sdl::timer::SDL_GetTicks(),
            }
        }
    }
}

impl Host {
    #[allow(unused)] // todo
    pub fn print(&self, text: &[u8]) {
        use std::io::Write;
        std::io::stdout().write_all(text).unwrap();
    }
}

/// An audio output stream. Null when the host has no usable audio device, in
/// which case writes are discarded — a machine without sound shouldn't stop a
/// program from running.
pub struct AudioStream(*mut sdl::audio::SDL_AudioStream);
unsafe impl Send for AudioStream {}

impl AudioStream {
    /// False when the host has no audio device. Callers should skip producing
    /// audio entirely rather than mixing into nothing.
    pub fn is_open(&self) -> bool {
        !self.0.is_null()
    }

    pub fn queued_bytes(&self) -> u32 {
        if self.0.is_null() {
            // Nothing is queued, because writes are discarded. Saying anything
            // else strands callers that wait for the queue to drain.
            return 0;
        }
        unsafe { sdl::audio::SDL_GetAudioStreamQueued(self.0) as u32 }
    }

    pub fn put_data(&self, data: &[u8]) {
        if self.0.is_null() {
            return;
        }
        unsafe {
            check(sdl::audio::SDL_PutAudioStreamData(
                self.0,
                data.as_ptr() as *const _,
                data.len() as i32,
            ))
        }
    }

    pub fn resume(&self) {
        if self.0.is_null() {
            return;
        }
        unsafe {
            check(sdl::audio::SDL_ResumeAudioStreamDevice(self.0));
        }
    }

    /// Stop consuming the queue, leaving it intact, so a later `resume` picks
    /// up where playback stopped.
    pub fn pause(&self) {
        if self.0.is_null() {
            return;
        }
        unsafe {
            check(sdl::audio::SDL_PauseAudioStreamDevice(self.0));
        }
    }

    /// Throw away whatever is queued but not yet played.
    pub fn clear(&self) {
        if self.0.is_null() {
            return;
        }
        unsafe {
            check(sdl::audio::SDL_ClearAudioStream(self.0));
        }
    }
}

impl Host {
    pub fn poll(&self) -> Option<host::Message> {
        self.main_thread.get().poll()
    }
    pub fn wait(&self) -> host::Message {
        self.main_thread.get().wait()
    }
    pub fn create_window(&self, title: &str, width: u32, height: u32) -> Window {
        self.main_thread.get().create_window(title, width, height)
    }

    pub fn gamepad_name(&self, index: usize) -> Option<String> {
        self.main_thread.get().gamepad_name(index)
    }
    pub fn gamepad(&self, index: usize) -> Option<host::GamepadState> {
        self.main_thread.get().gamepad(index)
    }

    pub fn create_audio_stream(&self, spec: host::AudioSpec) -> AudioStream {
        unsafe {
            // Audio is initialized here rather than up front: a program that
            // never makes a sound shouldn't need a working audio device, and a
            // headless run (which has no video either) still should get one.
            if !sdl::init::SDL_InitSubSystem(sdl::init::SDL_INIT_AUDIO) {
                let err = std::ffi::CStr::from_ptr(sdl::error::SDL_GetError());
                log::warn!("no audio output: {}", err.to_string_lossy());
                return AudioStream(std::ptr::null_mut());
            }
            let stream = sdl::audio::SDL_OpenAudioDeviceStream(
                sdl::audio::SDL_AudioDeviceID::DEFAULT_PLAYBACK,
                &sdl::audio::SDL_AudioSpec {
                    freq: spec.sample_rate as i32,
                    channels: spec.channels as i32,
                    format: sdl::audio::SDL_AudioFormat::S16LE,
                },
                None,                 // no callback
                std::ptr::null_mut(), // no userdata
            );
            if stream.is_null() {
                let err = std::ffi::CStr::from_ptr(sdl::error::SDL_GetError());
                log::warn!("no audio output: {}", err.to_string_lossy());
            }
            AudioStream(stream)
        }
    }

    pub fn time(&self) -> u32 {
        unsafe { sdl::timer::SDL_GetTicks() as u32 }
    }

    pub fn console_write(&self, text: &[u8]) {
        use std::io::Write;
        std::io::stdout().write_all(text).unwrap();
    }
}
