use runtime::Context;

use super::{WM, post_message, state};
use crate::Ptr;

pub(crate) const DISPLAY_RESOLUTIONS: [(u32, u32); 5] = [
    (640, 480),
    (800, 600),
    (1024, 768),
    (1280, 960),
    (1920, 1080),
];
const DEPTHS: [u32; 3] = [8, 16, 32];

// DEVMODEA's display fields through dmDisplayFrequency, present in both
// the original 148-byte structure and its later extensions.
const SIZE_OFFSET: u32 = 36;
const FIELDS_OFFSET: u32 = 40;
const DISPLAY_OFFSET: u32 = 104;
const DM_BITSPERPEL: u32 = 0x0004_0000;
const DM_PELSWIDTH: u32 = 0x0008_0000;
const DM_PELSHEIGHT: u32 = 0x0010_0000;
const DM_DISPLAYFLAGS: u32 = 0x0020_0000;
const DM_DISPLAYFREQUENCY: u32 = 0x0040_0000;
const DISPLAY_FIELDS: u32 =
    DM_BITSPERPEL | DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFLAGS | DM_DISPLAYFREQUENCY;

#[derive(Clone, Copy)]
pub(crate) struct DisplayMode {
    pub width: u32,
    pub height: u32,
    pub bpp: u32,
}

const DEFAULT_MODE: DisplayMode = DisplayMode {
    width: 640,
    height: 480,
    bpp: 32,
};
static DISPLAY_MODE: std::sync::Mutex<DisplayMode> = std::sync::Mutex::new(DEFAULT_MODE);

pub(crate) fn display_mode() -> DisplayMode {
    *DISPLAY_MODE.lock().unwrap()
}

pub(crate) fn replace_display_mode(mode: DisplayMode) -> DisplayMode {
    std::mem::replace(&mut *DISPLAY_MODE.lock().unwrap(), mode)
}

fn valid_devmode(ctx: &Context, addr: u32) -> bool {
    addr >= 0x1000
        && u64::from(addr - 0x1000) + 124 <= ctx.memory[0x1000..].len() as u64
        && ctx.memory.read::<u16>(addr + SIZE_OFFSET) >= 124
}

#[win32_derive::dllexport]
pub fn EnumDisplaySettingsA(
    ctx: &mut Context,
    _device: Ptr<u8>,
    index: u32,
    mode: Ptr<u8>,
) -> bool {
    if !valid_devmode(ctx, mode.addr) {
        return false;
    }
    const ENUM_CURRENT_SETTINGS: u32 = u32::MAX;
    const ENUM_REGISTRY_SETTINGS: u32 = u32::MAX - 1;
    let mode_value = match index {
        ENUM_CURRENT_SETTINGS => display_mode(),
        ENUM_REGISTRY_SETTINGS => DEFAULT_MODE,
        _ => {
            let index = index as usize;
            let Some(&(width, height)) = DISPLAY_RESOLUTIONS.get(index / DEPTHS.len()) else {
                return false;
            };
            DisplayMode {
                width,
                height,
                bpp: DEPTHS[index % DEPTHS.len()],
            }
        }
    };
    ctx.memory.write(mode.addr + FIELDS_OFFSET, DISPLAY_FIELDS);
    ctx.memory.write(
        mode.addr + DISPLAY_OFFSET,
        [
            mode_value.bpp,
            mode_value.width,
            mode_value.height,
            0,
            60u32,
        ],
    );
    true
}

#[win32_derive::dllexport]
pub fn ChangeDisplaySettingsA(ctx: &mut Context, mode: Ptr<u8>, flags: u32) -> i32 {
    const CDS_TEST: u32 = 0x2;
    const CDS_FULLSCREEN: u32 = 0x4;
    const CDS_RESET: u32 = 0x4000_0000;
    if flags & !(CDS_TEST | CDS_FULLSCREEN | CDS_RESET) != 0 {
        return -4; // DISP_CHANGE_BADFLAGS
    }

    let mut next = DEFAULT_MODE;
    if mode.addr != 0 {
        if !valid_devmode(ctx, mode.addr) {
            return -5; // DISP_CHANGE_BADPARAM
        }
        next = display_mode();
        let fields = ctx.memory.read::<u32>(mode.addr + FIELDS_OFFSET);
        let [bpp, width, height, display_flags, frequency] =
            ctx.memory.read::<[u32; 5]>(mode.addr + DISPLAY_OFFSET);
        if fields & DM_BITSPERPEL != 0 {
            next.bpp = bpp;
        }
        if fields & DM_PELSWIDTH != 0 {
            next.width = width;
        }
        if fields & DM_PELSHEIGHT != 0 {
            next.height = height;
        }
        if !DISPLAY_RESOLUTIONS.contains(&(next.width, next.height))
            || !DEPTHS.contains(&next.bpp)
            || (fields & DM_DISPLAYFLAGS != 0 && display_flags != 0)
            || (fields & DM_DISPLAYFREQUENCY != 0 && !matches!(frequency, 0 | 1 | 60))
        {
            return -2; // DISP_CHANGE_BADMODE
        }
    }

    if flags & CDS_TEST == 0 {
        replace_display_mode(next);
        if let Some(window) = state().window.borrow().as_ref() {
            let mut window = window.borrow_mut();
            if (window.width, window.height) != (next.width, next.height) {
                window.resize(ctx, next.width, next.height);
            }
            post_message(
                window.hwnd,
                WM::DISPLAYCHANGE as u32,
                next.bpp,
                (next.height << 16) | next.width,
            );
        }
    }
    0
}
