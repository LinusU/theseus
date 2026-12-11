use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    sync::{LazyLock, Mutex},
};

use runtime::Context;

use crate::{
    POINT, Ptr,
    dllexport::win32flags,
    trace,
    user32::{HACCEL, HWND, Window, char_for_key, lock_input, message_vkey, state},
};

/// If THESEUS_TRACE includes "wm", log all Windows messages.
static LOG_MESSAGES: LazyLock<bool> =
    LazyLock::new(|| !matches!(trace::get_uncached("wm"), trace::Trace::None));

pub type WPARAM = u32;
pub type LPARAM = u32;

static REGISTERED_MESSAGES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn register_window_message(ctx: &mut Context, name: String) -> u32 {
    if name.is_empty() || name.encode_utf16().count() > 255 {
        crate::kernel32::SetLastError(ctx, 87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let mut messages = REGISTERED_MESSAGES.lock().unwrap();
    if let Some(index) = messages.iter().position(|registered| registered == &name) {
        return 0xc000 + index as u32;
    }
    if messages.len() == 0x4000 {
        crate::kernel32::SetLastError(ctx, 8); // ERROR_NOT_ENOUGH_MEMORY
        return 0;
    }
    messages.push(name);
    0xbfff + messages.len() as u32
}

#[win32_derive::dllexport]
pub fn RegisterWindowMessageA(ctx: &mut Context, name: Ptr<u8>) -> u32 {
    let name = (name.addr != 0).then(|| ctx.memory.read_str(name.addr));
    register_window_message(ctx, name.unwrap_or_default())
}

#[win32_derive::dllexport]
pub fn RegisterWindowMessageW(ctx: &mut Context, name: Ptr<u16>) -> u32 {
    let name = (name.addr != 0).then(|| ctx.memory.read_wstr(name.addr).to_string_lossy());
    register_window_message(ctx, name.unwrap_or_default())
}

#[derive(win32_derive::ABIEnum, Debug)]
pub enum WM {
    MOVE = 0x3,
    SIZE = 0x5,
    ACTIVATE = 0x6,
    SETFOCUS = 0x7,
    KILLFOCUS = 0x8,
    PAINT = 0xf,
    QUIT = 0x12,
    SHOWWINDOW = 0x18,
    ACTIVATEAPP = 0x1c,
    DISPLAYCHANGE = 0x7e,
    KEYDOWN = 0x100,
    KEYUP = 0x101,
    CHAR = 0x102,
    SYSKEYDOWN = 0x104,
    SYSKEYUP = 0x105,
    SYSCHAR = 0x106,
    COMMAND = 0x111,
    MOUSEMOVE = 0x200,
    LBUTTONDOWN = 0x201,
    LBUTTONUP = 0x202,
    RBUTTONDOWN = 0x204,
    RBUTTONUP = 0x205,
    MBUTTONDOWN = 0x207,
    MBUTTONUP = 0x208,
    MOUSEWHEEL = 0x20a,
    MOUSELEAVE = 0x2a3,
}

#[repr(C)]
#[derive(Copy, Clone, Debug, zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct MSG {
    hwnd: HWND,
    message: u32,
    wParam: WPARAM,
    lParam: LPARAM,
    time: u32,
    pt: POINT,
}

#[derive(Default)]
pub struct MessageQueue {
    pub window: Option<Rc<RefCell<Window>>>,
    quit: Option<MSG>,
}

// Host events and messages posted by workers share the main window queue.
// Keep it separate from SDL window state so posters never borrow that state.
static MESSAGES: Mutex<VecDeque<MSG>> = Mutex::new(VecDeque::new());

thread_local! {
    static LAST_MESSAGE: Cell<(u32, POINT)> = const { Cell::new((0, POINT { x: 0, y: 0 })) };
}

#[win32_derive::dllexport]
pub fn GetMessageTime(_ctx: &mut Context) -> i32 {
    LAST_MESSAGE.get().0 as i32
}

#[win32_derive::dllexport]
pub fn GetMessagePos(_ctx: &mut Context) -> u32 {
    let point = LAST_MESSAGE.get().1;
    u32::from(point.x as u16) | (u32::from(point.y as u16) << 16)
}

fn cursor_snapshot() -> POINT {
    let point = {
        let input = lock_input();
        POINT {
            x: input.mouse.x,
            y: input.mouse.y,
        }
    };
    point.add(super::window::screen_origin())
}

win32flags! {
    pub struct MK {
        const LBUTTON = 0x0001;
        const RBUTTON = 0x0002;
        const SHIFT   = 0x0004;
        const CONTROL = 0x0008;
        const MBUTTON = 0x0010;
    }
}

fn mouse_button_to_wm(is_down: bool, message: &host::MouseMessage) -> WM {
    // Can't use a match here because MouseButton is a bitfield, not an enum.
    if message.button == host::MouseButton::Left {
        if is_down {
            return WM::LBUTTONDOWN;
        } else {
            return WM::LBUTTONUP;
        }
    } else if message.button == host::MouseButton::Right {
        if is_down {
            return WM::RBUTTONDOWN;
        } else {
            return WM::RBUTTONUP;
        }
    } else if message.button == host::MouseButton::Middle {
        if is_down {
            return WM::MBUTTONDOWN;
        } else {
            return WM::MBUTTONUP;
        }
    } else {
        return WM::MOUSEMOVE;
    }
}

fn mouse_msg(wm: WM, hwnd: HWND, message: &host::MouseMessage) -> MSG {
    let mut wParam = MK::empty();
    if message.buttons.contains(host::MouseButton::Left) {
        wParam |= MK::LBUTTON;
    }
    if message.buttons.contains(host::MouseButton::Middle) {
        wParam |= MK::MBUTTON;
    }
    if message.buttons.contains(host::MouseButton::Right) {
        wParam |= MK::RBUTTON;
    }

    MSG {
        hwnd,
        message: wm as u32,
        wParam: wParam.bits(),
        lParam: (message.y as u16 as u32) << 16 | message.x as u16 as u32,
        time: host::host().time(),
        pt: POINT {
            x: message.x as i32,
            y: message.y as i32,
        }
        .add(super::window::screen_origin()),
    }
}

fn key_msg(hwnd: HWND, key: &host::KeyMessage, down: bool) -> MSG {
    // lParam packs the key's physical details, as documented for WM_KEYDOWN.
    let mut lParam = 1; // repeat count; the host reports repeats one at a time
    lParam |= (key.scancode as u32) << 16;
    if key.extended {
        lParam |= 1 << 24;
    }
    // Bit 29 is set while alt is held, bit 30 holds the previous key state,
    // bit 31 marks the release.
    let alt = lock_input().key_down(0x12); // VK_MENU
    if alt {
        lParam |= 1 << 29;
    }
    if key.repeat || !down {
        lParam |= 1 << 30;
    }
    if !down {
        lParam |= 1 << 31;
    }

    // Keys pressed with alt held are "system" keys, as is alt itself.
    let system = alt || key.vkey == 0xa4 || key.vkey == 0xa5;
    let message = match (down, system) {
        (true, false) => WM::KEYDOWN,
        (false, false) => WM::KEYUP,
        (true, true) => WM::SYSKEYDOWN,
        (false, true) => WM::SYSKEYUP,
    };

    MSG {
        hwnd,
        message: message as u32,
        wParam: message_vkey(key.vkey) as u32,
        lParam,
        time: host::host().time(),
        pt: cursor_snapshot(),
    }
}

/// Post a message to the application's queue (e.g. synthetic activation
/// messages from ShowWindow).
pub fn post_message(hwnd: HWND, message: u32, wParam: WPARAM, lParam: LPARAM) {
    let msg = MSG {
        hwnd,
        message,
        wParam,
        lParam,
        time: host::host().time(),
        pt: cursor_snapshot(),
    };
    MESSAGES.lock().unwrap().push_back(msg);
}

#[win32_derive::dllexport]
pub fn WaitMessage(_ctx: &mut Context) -> bool {
    let mut queue = state().message_queue.borrow_mut();
    if queue.peek().is_none() {
        queue.wait_host();
    }
    true
}

impl MessageQueue {
    fn paint_msg(&self) -> Option<MSG> {
        let window = self.window.as_ref()?.borrow();
        if !window.dirty {
            return None;
        }

        Some(MSG {
            hwnd: window.hwnd,
            message: WM::PAINT as u32,
            wParam: 0,
            lParam: 0,
            time: host::host().time(),
            pt: cursor_snapshot(),
        })
    }

    fn peek(&mut self) -> Option<MSG> {
        if let Some(msg) = MESSAGES.lock().unwrap().front().copied() {
            Some(msg)
        } else if self.quit.is_some() {
            self.quit
        } else {
            self.paint_msg()
        }
    }

    fn pop(&mut self) -> Option<MSG> {
        if let Some(msg) = MESSAGES.lock().unwrap().pop_front() {
            Some(msg)
        } else if self.quit.is_some() {
            self.quit.take()
        } else {
            self.paint_msg()
        }
    }

    /// Pop one message, waiting for a new one if necessary.
    fn read(&mut self) -> MSG {
        loop {
            if let Some(msg) = self.pop() {
                return msg;
            }
            self.wait_host();
        }
    }

    /// Read one pending host message, if any available.
    fn poll_host(&mut self) {
        let Some(message) = host::host().poll() else {
            return;
        };
        self.enqueue_message(message);
    }

    /// Read every pending host message. DirectInput calls this to refresh
    /// input state without going through the window message queue.
    pub fn poll_host_all(&mut self) {
        while let Some(message) = host::host().poll() {
            self.enqueue_message(message);
        }
    }

    /// Wait for a new message to arrive.
    fn wait_host(&mut self) {
        let message = host::host().wait();
        self.enqueue_message(message);
    }

    fn enqueue_message(&mut self, msg: host::Message) {
        #[cfg(not(target_family = "wasm"))]
        if matches!(msg, host::Message::Paint) {
            if let Some(window) = &self.window {
                window.borrow_mut().dirty = true;
            }
            return;
        }

        if matches!(msg, host::Message::MouseLeave) {
            if let Some(hwnd) = state().mouse_leave.take() {
                MESSAGES.lock().unwrap().push_back(MSG {
                    hwnd,
                    message: WM::MOUSELEAVE as u32,
                    wParam: 0,
                    lParam: 0,
                    time: host::host().time(),
                    pt: cursor_snapshot(),
                });
            }
            return;
        }

        // Every host input event updates the shared input state, whether or not
        // the app reads it through the message queue: DirectInput reads the
        // same state, and this is the only place host events are consumed.
        {
            let mut input = lock_input();
            match &msg {
                host::Message::KeyDown(key) => input.on_key(key, true),
                host::Message::KeyUp(key) => input.on_key(key, false),
                host::Message::MouseDown(mouse)
                | host::Message::MouseUp(mouse)
                | host::Message::MouseMove(mouse) => input.on_mouse(mouse),
                host::Message::MouseWheel(mouse, delta) => input.on_mouse_wheel(mouse, *delta),
                _ => {}
            }
        }

        let msg = self.msg_from_message(msg);
        if *LOG_MESSAGES {
            log::info!("{:#x?}", msg);
        }

        // PAINT/TIMER/QUIT are in special queues.
        if msg.message == WM::QUIT as u32 {
            self.quit = Some(msg);
        } else {
            MESSAGES.lock().unwrap().push_back(msg);
        }
    }

    fn msg_from_message(&self, message: host::Message) -> MSG {
        use host::Message::*;
        let hwnd = self.window.as_ref().unwrap().borrow().hwnd;
        match message {
            MouseDown(mouse) => mouse_msg(mouse_button_to_wm(true, &mouse), hwnd, &mouse),
            MouseUp(mouse) => mouse_msg(mouse_button_to_wm(false, &mouse), hwnd, &mouse),
            MouseMove(mouse) => mouse_msg(WM::MOUSEMOVE, hwnd, &mouse),
            MouseWheel(mouse, delta) => {
                let mut msg = mouse_msg(WM::MOUSEWHEEL, hwnd, &mouse);
                let input = lock_input();
                if input.key_down(0x10) {
                    msg.wParam |= MK::SHIFT.bits();
                }
                if input.key_down(0x11) {
                    msg.wParam |= MK::CONTROL.bits();
                }
                msg.wParam |= u32::from(delta as u16) << 16;
                msg.lParam = u32::from(msg.pt.y as u16) << 16 | u32::from(msg.pt.x as u16);
                msg
            }
            MouseLeave => unreachable!(),
            KeyDown(key) => key_msg(hwnd, &key, true),
            KeyUp(key) => key_msg(hwnd, &key, false),
            #[cfg(not(target_family = "wasm"))]
            Paint => unreachable!(),
            #[cfg(not(target_family = "wasm"))]
            Quit => {
                MSG {
                    hwnd,
                    message: WM::QUIT as u32,
                    wParam: 0, // todo
                    lParam: 0, // todo
                    time: host::host().time(),
                    pt: cursor_snapshot(),
                }
            }
        }
    }
}

#[win32_derive::dllexport]
pub fn DispatchMessageA(ctx: &mut Context, lpMsg: Ptr<MSG>) -> u32 {
    DispatchMessageW(ctx, lpMsg)
}

#[win32_derive::dllexport]
pub fn DispatchMessageW(ctx: &mut Context, lpMsg: Ptr<MSG>) -> u32 {
    let Some(msg) = lpMsg.read(&ctx.memory) else {
        return 0;
    };
    dispatch_window_message(ctx, msg.hwnd, msg.message, msg.wParam, msg.lParam)
}

fn dispatch_window_message(
    ctx: &mut Context,
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> u32 {
    let wndproc = state()
        .wndclass
        .borrow()
        .as_ref()
        .map(|class| class.wndproc);
    let Some(wndproc) = wndproc else {
        return 0;
    };
    ctx.call32_x86(wndproc, vec![hwnd.to_raw(), message, wparam, lparam]);
    ctx.cpu.regs.eax
}

#[win32_derive::dllexport]
pub fn TranslateMessage(ctx: &mut Context, lpMsg: Ptr<MSG>) -> bool {
    let Some(msg) = lpMsg.read(&ctx.memory) else {
        return false;
    };
    if msg.message != WM::KEYDOWN as u32 {
        return false;
    }
    let Some(ch) = char_for_key(msg.wParam as u8) else {
        return false;
    };
    // The character message follows the key message in the queue, so the app
    // sees it on its next pump.
    post_message(msg.hwnd, WM::CHAR as u32, ch as u32, msg.lParam);
    true
}

#[win32_derive::dllexport]
pub fn PeekMessageA(
    ctx: &mut Context,
    lpMsg: Ptr<MSG>,
    hWnd: HWND,
    _wMsgFilterMin: u32,
    _wMsgFilterMax: u32,
    wRemoveMsg: u32, /* PEEK_MESSAGE_REMOVE_TYPE */
) -> bool {
    let remove = match wRemoveMsg {
        0 => false,   // PM_NOREMOVE
        1 => true,    // PM_REMOVE
        _ => todo!(), // e.g. PM_NOYIELD
    };
    // Games poll for messages every frame; keep the audio mixer fed from here
    // too, in case the app renders without flipping.
    crate::dsound::pump(ctx);

    let mut queue = state().message_queue.borrow_mut();
    queue.poll_host();
    let Some(msg) = queue.peek() else {
        return false;
    };

    if hWnd.is_null() {
    } else if hWnd.is_invalid() {
        // TODO: only null hwnd messages
        assert!(msg.hwnd.is_null());
    } else {
        // TODO: only matching messages
        assert_eq!(msg.hwnd, hWnd);
    }
    lpMsg.write(&mut ctx.memory, msg).unwrap();
    LAST_MESSAGE.set((msg.time, msg.pt));
    if remove {
        queue.pop();
    }
    true
}

#[win32_derive::dllexport]
pub fn PeekMessageW(
    ctx: &mut Context,
    lpMsg: Ptr<MSG>,
    hWnd: HWND,
    wMsgFilterMin: u32,
    wMsgFilterMax: u32,
    wRemoveMsg: u32, /* PEEK_MESSAGE_REMOVE_TYPE */
) -> bool {
    PeekMessageA(ctx, lpMsg, hWnd, wMsgFilterMin, wMsgFilterMax, wRemoveMsg)
}

#[win32_derive::dllexport]
pub fn GetMessageA(
    ctx: &mut Context,
    lpMsg: Ptr<MSG>,
    hWnd: HWND,
    wMsgFilterMin: u32,
    wMsgFilterMax: u32,
) -> i32 {
    GetMessageW(ctx, lpMsg, hWnd, wMsgFilterMin, wMsgFilterMax)
}

#[win32_derive::dllexport]
pub fn GetMessageW(
    ctx: &mut Context,
    lpMsg: Ptr<MSG>,
    hWnd: HWND,
    _wMsgFilterMin: u32,
    _wMsgFilterMax: u32,
) -> i32 {
    let msg = state().message_queue.borrow_mut().read();
    if msg.message == WM::QUIT as u32 {
        lpMsg.write(&mut ctx.memory, msg).unwrap();
        LAST_MESSAGE.set((msg.time, msg.pt));
        return 0;
    }

    if hWnd.is_null() {
    } else if hWnd.is_invalid() {
        // TODO: only null hwnd messages
        assert!(msg.hwnd.is_null());
    } else {
        // TODO: only matching messages
        assert_eq!(msg.hwnd, hWnd);
    }
    lpMsg.write(&mut ctx.memory, msg).unwrap();
    LAST_MESSAGE.set((msg.time, msg.pt));

    1 // no error, no WM_QUIT
}

#[win32_derive::dllexport]
pub fn TranslateAcceleratorA(ctx: &mut Context, hwnd: HWND, table: HACCEL, msg: Ptr<MSG>) -> i32 {
    TranslateAcceleratorW(ctx, hwnd, table, msg)
}

#[win32_derive::dllexport]
pub fn TranslateAcceleratorW(ctx: &mut Context, hwnd: HWND, table: HACCEL, msg: Ptr<MSG>) -> i32 {
    let Some(msg) = msg.read(&ctx.memory) else {
        return 0;
    };
    let virtual_key = match WM::try_from(msg.message) {
        Ok(WM::KEYDOWN | WM::SYSKEYDOWN) => true,
        Ok(WM::CHAR | WM::SYSCHAR) => false,
        _ => return 0,
    };
    let Some(size) = state().accelerators.borrow().get(&table).copied() else {
        return 0;
    };
    if !super::IsWindow(ctx, hwnd) {
        return 0;
    }
    const FVIRTKEY: u16 = 0x01;
    const FSHIFT: u16 = 0x04;
    const FCONTROL: u16 = 0x08;
    const FALT: u16 = 0x10;
    const FLAST: u16 = 0x80;
    let modifiers = {
        let input = lock_input();
        u16::from(input.key_down(0x10)) * FSHIFT
            | u16::from(input.key_down(0x11)) * FCONTROL
            | u16::from(input.key_down(0x12) || msg.lParam & (1 << 29) != 0) * FALT
    };
    let mut command = None;
    for entry in ctx.memory[table..table + size].chunks_exact(8) {
        let flags = u16::from_le_bytes([entry[0], entry[1]]);
        let key = u16::from_le_bytes([entry[2], entry[3]]);
        let modifier_mask = if virtual_key {
            FSHIFT | FCONTROL | FALT
        } else {
            FALT
        };
        if (flags & FVIRTKEY != 0) == virtual_key
            && u32::from(key) == msg.wParam
            && flags & modifier_mask == modifiers & modifier_mask
        {
            command = Some(u16::from_le_bytes([entry[4], entry[5]]));
            break;
        }
        if flags & FLAST != 0 {
            break;
        }
    }
    let Some(command) = command else { return 0 };
    SendMessageW(
        ctx,
        hwnd,
        WM::COMMAND as u32,
        0x10000 | u32::from(command),
        0,
    );
    1
}

#[win32_derive::dllexport]
pub fn PostQuitMessage(_ctx: &mut Context, nExitCode: i32) {
    let mut queue = state().message_queue.borrow_mut();
    queue.quit = Some(MSG {
        hwnd: HWND::null(),
        message: WM::QUIT as u32,
        wParam: nExitCode as u32,
        lParam: 0,
        time: host::host().time(),
        pt: cursor_snapshot(),
    });
}

#[win32_derive::dllexport]
pub fn PostMessageW(
    _ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: WPARAM,
    lParam: LPARAM,
) -> bool {
    post_message(hWnd, Msg, wParam, lParam);
    true
}

#[win32_derive::dllexport]
pub fn PostMessageA(
    _ctx: &mut Context,
    hWnd: HWND,
    Msg: u32,
    wParam: WPARAM,
    lParam: LPARAM,
) -> bool {
    post_message(hWnd, Msg, wParam, lParam);
    true
}

#[win32_derive::dllexport]
pub fn SendMessageA(
    ctx: &mut Context,
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> u32 {
    SendMessageW(ctx, hwnd, message, wparam, lparam)
}

#[win32_derive::dllexport]
pub fn SendMessageW(
    ctx: &mut Context,
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> u32 {
    if !super::IsWindow(ctx, hwnd) {
        crate::kernel32::SetLastError(ctx, 1400); // ERROR_INVALID_WINDOW_HANDLE
        return 0;
    }
    dispatch_window_message(ctx, hwnd, message, wparam, lparam)
}
