mod cursor;
mod dialog;
mod display;
mod input;
mod message;
mod misc;
mod rect;
mod resource;
mod window;

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    rc::Rc,
};

pub use cursor::*;
pub use dialog::*;
pub use display::*;
pub use input::*;
pub use message::*;
pub use misc::*;
pub use rect::*;
pub use resource::*;
pub use window::*;

use crate::HANDLE;

pub type HWND = HANDLE;
pub type HMENU = u32;
pub type HINSTANCE = u32;
pub type HCURSOR = u32;
pub type HICON = u32;
pub type HACCEL = u32;

pub struct State {
    pub wndclass: RefCell<Option<WndClass>>,
    pub window: RefCell<Option<Rc<RefCell<Window>>>>,
    message_queue: RefCell<MessageQueue>,
    pub input: RefCell<Input>,
    pub cursors: RefCell<Cursors>,
    display_mode: Cell<display::DisplayMode>,
    accelerators: RefCell<HashMap<HACCEL, u32>>,
    mouse_leave: Cell<Option<HWND>>,
}

// TODO: reuse locking pattern from kernel32
// XXX sdl is not thread-safe so we cannot put it in a Mutex anyway, argh
struct StaticState(OnceCell<State>);
unsafe impl Sync for StaticState {}

static STATE: StaticState = StaticState(OnceCell::new());

pub fn state() -> &'static State {
    STATE.0.get_or_init(|| State {
        window: Default::default(),
        wndclass: Default::default(),
        message_queue: Default::default(),
        input: Default::default(),
        cursors: Default::default(),
        display_mode: Default::default(),
        accelerators: Default::default(),
        mouse_leave: Default::default(),
    })
}
