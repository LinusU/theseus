use runtime::Context;

use crate::{
    kernel32, stub,
    winmm::{state, winmm_main},
};

pub struct Timer {
    pub period: u32,
    pub next: u32,
    pub callback: u32,
    pub user_data: u32,
}

#[win32_derive::dllexport]
pub fn timeGetTime(_ctx: &mut Context) -> u32 {
    host::host().time()
}

#[derive(Debug)]
pub struct TIME {
    periodic: bool,
    #[allow(unused)]
    event: (), // todo
}

impl crate::dllexport::FromABIParam for TIME {
    fn from_abi(val: u32) -> Self {
        // kind of a bitfield, kind of an enum
        let periodic = (val & 0xF) != 0;
        assert_eq!(periodic, true);
        let event = match val & 0xF0 {
            0x00 => (),      // FUNCTION
            0x10 => todo!(), // EVENT_SET
            0x20 => todo!(), // EVENT_PULSE
            _ => unimplemented!(),
        };
        TIME { periodic, event }
    }
}

#[win32_derive::dllexport]
pub fn timeSetEvent(
    ctx: &mut Context,
    uDelay: u32,
    _uResolution: u32,
    lpTimeProc: u32,
    dwUser: u32,
    fuEvent: TIME,
) -> u32 {
    assert_eq!(fuEvent.periodic, true);

    let mut state = state();
    assert!(state.timer.is_none());
    state.timer = Some(Timer {
        period: uDelay,
        next: host::host().time() + uDelay,
        callback: lpTimeProc,
        user_data: dwUser,
    });
    kernel32::lock().create_thread(ctx, "winmm".into(), false, |ctx| {
        winmm_main(ctx);
    });

    stub!(1)
}

#[win32_derive::dllexport]
pub fn timeKillEvent(_ctx: &mut Context, _uTimerID: u32) -> u32 {
    todo!()
}

const TIMER_MIN_MS: u32 = 1;
const TIMER_MAX_MS: u32 = 1_000_000;
const TIMERR_NOCANDO: u32 = 97;
const TIMERR_STRUCT: u32 = 129;

#[win32_derive::dllexport]
pub fn timeGetDevCaps(ctx: &mut Context, caps: crate::Ptr<[u32; 2]>, size: u32) -> u32 {
    if size < 8
        || caps.addr < 0x1000
        || (caps.addr as usize).saturating_add(8) > ctx.memory.bytes.len()
    {
        return TIMERR_STRUCT;
    }
    ctx.memory.write(caps.addr, [TIMER_MIN_MS, TIMER_MAX_MS]);
    0
}

#[win32_derive::dllexport]
pub fn timeBeginPeriod(_ctx: &mut Context, period: u32) -> u32 {
    // The guest multimedia clock already has 1 ms granularity.
    if (TIMER_MIN_MS..=TIMER_MAX_MS).contains(&period) {
        0
    } else {
        TIMERR_NOCANDO
    }
}

#[win32_derive::dllexport]
pub fn timeEndPeriod(ctx: &mut Context, period: u32) -> u32 {
    timeBeginPeriod(ctx, period)
}
