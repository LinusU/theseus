//! Hooks for a program that drives the guest from outside: it delivers input
//! without a window, sees each presented frame, and can stop the guest's clock.
//!
//! Nothing here is active unless a controller installs it, so a program run
//! the ordinary way behaves as before.

use std::{
    collections::VecDeque,
    sync::{Mutex, OnceLock},
};

use crate::Message;

static INJECTED: Mutex<VecDeque<Message>> = Mutex::new(VecDeque::new());

/// Queue a message as if the host window had received it. The guest reads it
/// the next time it polls or waits for input, ahead of the window's own.
pub fn inject(message: Message) {
    INJECTED.lock().unwrap().push_back(message);
}

pub(crate) fn take_injected() -> Option<Message> {
    INJECTED.lock().unwrap().pop_front()
}

/// Called with each frame the guest presents: RGBA pixels, width and height.
/// It runs on the presenting guest thread, which waits for it to return.
pub type PresentHook = Box<dyn Fn(&[u8], u32, u32) + Send + Sync>;

static PRESENT: OnceLock<PresentHook> = OnceLock::new();

/// Install the hook for presented frames. Only the first call has an effect.
pub fn set_present_hook(hook: PresentHook) {
    let _ = PRESENT.set(hook);
}

pub(crate) fn present_hook() -> Option<&'static PresentHook> {
    PRESENT.get()
}

/// Called instead of ending the process when the guest exits, with its exit
/// code. If it returns, the process ends as it would have.
pub type ExitHook = Box<dyn Fn(u32) + Send + Sync>;

static EXIT: OnceLock<ExitHook> = OnceLock::new();

/// Install the hook for the guest's exit. Only the first call has an effect.
pub fn set_exit_hook(hook: ExitHook) {
    let _ = EXIT.set(hook);
}

/// End the guest with `code`: through the exit hook if one is installed, else
/// by ending the process.
pub fn exit(code: u32) -> ! {
    if let Some(hook) = EXIT.get() {
        hook(code);
    }
    std::process::exit(code as i32);
}

/// How long the guest clock has been stopped, in microseconds, and since when
/// (host microseconds) if it is stopped now.
struct Clock {
    paused_total: u64,
    paused_since: Option<u64>,
}

static CLOCK: Mutex<Clock> = Mutex::new(Clock {
    paused_total: 0,
    paused_since: None,
});

/// Stop the guest's clock: the time and performance counter the guest reads
/// hold still until [`resume_clock`], and resume from there.
pub fn pause_clock() {
    let now = crate::host().raw_performance_counter();
    let mut clock = CLOCK.lock().unwrap();
    if clock.paused_since.is_none() {
        clock.paused_since = Some(now);
    }
}

pub fn resume_clock() {
    let now = crate::host().raw_performance_counter();
    let mut clock = CLOCK.lock().unwrap();
    if let Some(since) = clock.paused_since.take() {
        clock.paused_total += now.saturating_sub(since);
    }
}

/// Turn a host microsecond count into guest time, leaving out stopped spans.
pub(crate) fn guest_micros(raw: u64) -> u64 {
    let clock = CLOCK.lock().unwrap();
    let raw = clock.paused_since.map_or(raw, |since| raw.min(since));
    raw.saturating_sub(clock.paused_total)
}
