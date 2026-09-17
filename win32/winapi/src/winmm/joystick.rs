//! Joystick API. The host's gamepads show up as joysticks, the way Windows'
//! Xbox controller driver presents them: X/Y are the left stick, Z both
//! triggers, R/U the right stick, and the d-pad is the point-of-view hat.

use runtime::Context;

use crate::user32;

const JOYERR_NOERROR: u32 = 0;
const JOYERR_PARMS: u32 = 165;
const JOYERR_UNPLUGGED: u32 = 167;

/// How many joysticks the driver supports, whether or not they're connected.
const MAX_JOYSTICKS: u32 = 16;

const JOY_RETURNX: u32 = 0x1;
const JOY_RETURNY: u32 = 0x2;
const JOY_RETURNZ: u32 = 0x4;
const JOY_RETURNR: u32 = 0x8;
const JOY_RETURNU: u32 = 0x10;
const JOY_RETURNV: u32 = 0x20;
const JOY_RETURNPOV: u32 = 0x40;
const JOY_RETURNBUTTONS: u32 = 0x80;
const JOY_RETURNPOVCTS: u32 = 0x200;

const JOY_POVCENTERED: u32 = 0xffff;

const JOYCAPS_HASZ: u32 = 0x1;
const JOYCAPS_HASR: u32 = 0x2;
const JOYCAPS_HASU: u32 = 0x4;
const JOYCAPS_HASPOV: u32 = 0x10;
const JOYCAPS_POVCTS: u32 = 0x40;

/// Buttons in the order the Xbox controller driver numbers them.
const BUTTONS: [host::GamepadButton; 10] = {
    use host::GamepadButton as B;
    [
        B::South,
        B::East,
        B::West,
        B::North,
        B::LeftShoulder,
        B::RightShoulder,
        B::Back,
        B::Start,
        B::LeftStick,
        B::RightStick,
    ]
};

#[repr(C)]
#[derive(zerocopy::IntoBytes, zerocopy::Immutable)]
struct JOYCAPSA {
    wMid: u16,
    wPid: u16,
    szPname: [u8; 32],
    wXmin: u32,
    wXmax: u32,
    wYmin: u32,
    wYmax: u32,
    wZmin: u32,
    wZmax: u32,
    wNumButtons: u32,
    wPeriodMin: u32,
    wPeriodMax: u32,
    wRmin: u32,
    wRmax: u32,
    wUmin: u32,
    wUmax: u32,
    wVmin: u32,
    wVmax: u32,
    wCaps: u32,
    wMaxAxes: u32,
    wNumAxes: u32,
    wMaxButtons: u32,
    szRegKey: [u8; 32],
    szOEMVxD: [u8; 260],
}

#[repr(C)]
#[derive(zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::Immutable)]
struct JOYINFOEX {
    dwSize: u32,
    dwFlags: u32,
    dwXpos: u32,
    dwYpos: u32,
    dwZpos: u32,
    dwRpos: u32,
    dwUpos: u32,
    dwVpos: u32,
    dwButtons: u32,
    dwButtonNumber: u32,
    dwPOV: u32,
    dwReserved1: u32,
    dwReserved2: u32,
}

/// A NUL-terminated copy of `s`, cut to fit `N` bytes.
fn cstr<const N: usize>(s: &str) -> [u8; N] {
    let mut buf = [0; N];
    let len = s.len().min(N - 1);
    buf[..len].copy_from_slice(&s.as_bytes()[..len]);
    buf
}

#[win32_derive::dllexport]
pub fn joyGetNumDevs(_ctx: &mut Context) -> u32 {
    MAX_JOYSTICKS
}

#[win32_derive::dllexport]
pub fn joyGetDevCapsA(ctx: &mut Context, uJoyID: u32, pjc: u32, cbjc: u32) -> u32 {
    if pjc == 0 || cbjc as usize != std::mem::size_of::<JOYCAPSA>() {
        return JOYERR_PARMS;
    }
    let Some(name) = host::host().gamepad_name(uJoyID as usize) else {
        return JOYERR_PARMS;
    };
    log::info!("joystick {uJoyID}: {name}");
    let full = 0xffff;
    let caps = JOYCAPSA {
        wMid: 0x045e, // Microsoft
        wPid: 0x028e, // Xbox 360 controller
        szPname: cstr(&name),
        wXmin: 0,
        wXmax: full,
        wYmin: 0,
        wYmax: full,
        wZmin: 0,
        wZmax: full,
        wNumButtons: BUTTONS.len() as u32,
        wPeriodMin: 10,
        wPeriodMax: 1000,
        wRmin: 0,
        wRmax: full,
        wUmin: 0,
        wUmax: full,
        wVmin: 0,
        wVmax: 0,
        wCaps: JOYCAPS_HASZ | JOYCAPS_HASR | JOYCAPS_HASU | JOYCAPS_HASPOV | JOYCAPS_POVCTS,
        wMaxAxes: 6,
        wNumAxes: 5,
        wMaxButtons: 32,
        szRegKey: cstr("DINPUT.DLL"),
        szOEMVxD: [0; 260],
    };
    ctx.memory.write(pjc, caps);
    JOYERR_NOERROR
}

/// A stick axis (-32768..=32767) as a joystick position (0..=65535).
fn axis(value: i16) -> u32 {
    (value as i32 + 0x8000) as u32
}

/// The d-pad as a point-of-view angle, in hundredths of a degree clockwise
/// from up.
fn pov(buttons: host::GamepadButton) -> u32 {
    use host::GamepadButton as B;
    let pressed = |b| buttons.contains(b) as i32;
    let x = pressed(B::DpadRight) - pressed(B::DpadLeft);
    let y = pressed(B::DpadDown) - pressed(B::DpadUp);
    match (x, y) {
        (0, -1) => 0,
        (1, -1) => 4500,
        (1, 0) => 9000,
        (1, 1) => 13500,
        (0, 1) => 18000,
        (-1, 1) => 22500,
        (-1, 0) => 27000,
        (-1, -1) => 31500,
        _ => JOY_POVCENTERED,
    }
}

#[win32_derive::dllexport]
pub fn joyGetPosEx(ctx: &mut Context, uJoyID: u32, pji: u32) -> u32 {
    if pji == 0 || uJoyID >= MAX_JOYSTICKS {
        return JOYERR_PARMS;
    }
    let mut info = ctx.memory.read::<JOYINFOEX>(pji);
    if info.dwSize as usize != std::mem::size_of::<JOYINFOEX>() {
        return JOYERR_PARMS;
    }
    user32::pump_host_input();
    let Some(pad) = host::host().gamepad(uJoyID as usize) else {
        return JOYERR_UNPLUGGED;
    };

    let flags = info.dwFlags;
    if flags & JOY_RETURNX != 0 {
        info.dwXpos = axis(pad.left_stick.0);
    }
    if flags & JOY_RETURNY != 0 {
        info.dwYpos = axis(pad.left_stick.1);
    }
    if flags & JOY_RETURNZ != 0 {
        // The left trigger pushes Z up and the right one down, so pressing
        // both reads as neither.
        info.dwZpos = axis(pad.left_trigger - pad.right_trigger);
    }
    if flags & JOY_RETURNR != 0 {
        info.dwRpos = axis(pad.right_stick.1);
    }
    if flags & JOY_RETURNU != 0 {
        info.dwUpos = axis(pad.right_stick.0);
    }
    if flags & JOY_RETURNV != 0 {
        info.dwVpos = 0;
    }
    if flags & JOY_RETURNBUTTONS != 0 {
        info.dwButtons = BUTTONS
            .iter()
            .enumerate()
            .filter(|&(_, &button)| pad.buttons.contains(button))
            .fold(0, |bits, (i, _)| bits | 1 << i);
        // Documented only as the "current button number"; report how many
        // are held.
        info.dwButtonNumber = info.dwButtons.count_ones();
    }
    if flags & (JOY_RETURNPOV | JOY_RETURNPOVCTS) != 0 {
        info.dwPOV = pov(pad.buttons);
    }
    ctx.memory.write(pji, info);
    JOYERR_NOERROR
}
