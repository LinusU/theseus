use std::{
    collections::BTreeMap,
    sync::{Condvar, Mutex},
    time::Duration,
};

use runtime::Context;

use crate::{HANDLE, kernel32};

const PERIODIC: u32 = 1;
const CALLBACK_EVENT_SET: u32 = 0x10;
const KILL_SYNCHRONOUS: u32 = 0x100;

#[derive(Clone, Copy)]
struct Timer {
    period: u32,
    next: u32,
    notify: Notification,
    periodic: bool,
    synchronous: bool,
}

#[derive(Clone, Copy)]
enum Notification {
    Function { address: u32, user: u32 },
    Event(HANDLE),
}

struct Timers {
    entries: BTreeMap<u32, Timer>,
    next_id: u32,
    worker_running: bool,
    // The guest callback runs with the queue unlocked and can call timeKillEvent.
    in_flight: Option<(u32, u32, bool)>,
}

static TIMERS: Mutex<Timers> = Mutex::new(Timers {
    entries: BTreeMap::new(),
    next_id: 1,
    worker_running: false,
    in_flight: None,
});
static CHANGED: Condvar = Condvar::new();

impl Timers {
    fn add(&mut self, timer: Timer) -> u32 {
        loop {
            let id = self.next_id;
            self.next_id = id.wrapping_add(1).max(1);
            if let std::collections::btree_map::Entry::Vacant(slot) = self.entries.entry(id) {
                slot.insert(timer);
                return id;
            }
        }
    }
}

fn run_timers(ctx: &mut Context) {
    let mut timers = TIMERS.lock().unwrap();
    loop {
        let now = host::host().time();
        let Some((id, wait)) = timers
            .entries
            .iter()
            .map(|(&id, timer)| (id, timer.next.wrapping_sub(now) as i32))
            .min_by_key(|&(_, wait)| wait)
        else {
            timers = CHANGED.wait(timers).unwrap();
            continue;
        };
        if wait > 0 {
            timers = CHANGED
                .wait_timeout(timers, Duration::from_millis(wait as u64))
                .unwrap()
                .0;
            continue;
        }
        let timer = timers.entries[&id];
        if timer.periodic {
            // Skip missed periods without shifting the next deadline or bunching callbacks.
            let until_next = timer.period - now.wrapping_sub(timer.next) % timer.period;
            timers.entries.get_mut(&id).unwrap().next = now.wrapping_add(until_next);
        } else {
            timers.entries.remove(&id);
        }
        timers.in_flight = Some((id, ctx.thread_id, timer.synchronous));
        drop(timers);
        match timer.notify {
            Notification::Function { address, user } => {
                let callback = ctx.indirect32(address);
                ctx.call32_x86(callback, vec![id, 0, user, 0, 0]);
            }
            Notification::Event(handle) => {
                kernel32::SetEvent(ctx, handle);
            }
        }
        timers = TIMERS.lock().unwrap();
        timers.in_flight = None;
        CHANGED.notify_all();
    }
}

#[win32_derive::dllexport]
pub fn timeGetTime(_ctx: &mut Context) -> u32 {
    host::host().time()
}

#[win32_derive::dllexport]
pub fn timeSetEvent(
    ctx: &mut Context,
    uDelay: u32,
    _uResolution: u32,
    lpTimeProc: u32,
    dwUser: u32,
    fuEvent: u32,
) -> u32 {
    if !(TIMER_MIN_MS..=TIMER_MAX_MS).contains(&uDelay)
        || lpTimeProc == 0
        || fuEvent & !(PERIODIC | CALLBACK_EVENT_SET | KILL_SYNCHRONOUS) != 0
    {
        return 0;
    }
    let notify = if fuEvent & CALLBACK_EVENT_SET != 0 {
        Notification::Event(HANDLE::from_raw(lpTimeProc))
    } else {
        Notification::Function {
            address: lpTimeProc,
            user: dwUser,
        }
    };
    let mut timers = TIMERS.lock().unwrap();
    let id = timers.add(Timer {
        period: uDelay,
        next: host::host().time().wrapping_add(uDelay),
        notify,
        periodic: fuEvent & PERIODIC != 0,
        synchronous: fuEvent & KILL_SYNCHRONOUS != 0,
    });
    if !timers.worker_running {
        let worker = kernel32::lock().create_thread(ctx, "winmm".into(), false, run_timers);
        if worker.is_null() {
            timers.entries.remove(&id);
            return 0;
        }
        timers.worker_running = true;
    }
    CHANGED.notify_all();
    id
}

#[win32_derive::dllexport]
pub fn timeKillEvent(ctx: &mut Context, uTimerID: u32) -> u32 {
    let mut timers = TIMERS.lock().unwrap();
    let active = timers
        .entries
        .remove(&uTimerID)
        .map(|timer| timer.synchronous);
    let in_flight = timers.in_flight.filter(|&(id, _, _)| id == uTimerID);
    let Some(synchronous) = active.or_else(|| in_flight.map(|(_, _, synchronous)| synchronous))
    else {
        return 5; // MMSYSERR_INVALHANDLE
    };
    CHANGED.notify_all();
    if synchronous {
        drop(
            CHANGED
                .wait_while(timers, |timers| {
                    timers
                        .in_flight
                        .is_some_and(|(id, thread, _)| id == uTimerID && thread != ctx.thread_id)
                })
                .unwrap(),
        );
    }
    0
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

#[cfg(test)]
mod tests {
    use super::*;
    use runtime::{CPU, Memory};

    #[test]
    fn cancels_only_the_requested_timer() {
        let mut ctx = Context {
            cpu: CPU::default(),
            thread_handle: 0,
            thread_id: 0,
            memory: Memory::leak_new(0x4000),
            blocks: &[],
            cache: Default::default(),
            recent: [Context::return_from_x86; 4],
        };
        let timer = Timer {
            period: 10,
            next: 10,
            notify: Notification::Event(HANDLE::null()),
            periodic: true,
            synchronous: false,
        };
        let (first, second) = {
            let mut timers = TIMERS.lock().unwrap();
            (timers.add(timer), timers.add(timer))
        };
        assert_ne!(first, second);
        assert_eq!(timeKillEvent(&mut ctx, first), 0);
        assert_eq!(timeKillEvent(&mut ctx, first), 5);
        assert_eq!(timeKillEvent(&mut ctx, second), 0);
        assert!(TIMERS.lock().unwrap().entries.is_empty());
    }
}
