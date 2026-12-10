use std::sync::{Condvar, Mutex};

use runtime::Context;

// Serialize accesses to the guest bookkeeping without holding the kernel state
// lock while a guest thread sleeps.
static ACCESS: Mutex<()> = Mutex::new(());
static RELEASED: Condvar = Condvar::new();

fn initialize(ctx: &mut Context, address: u32, spin: u32) {
    let _guard = ACCESS.lock().unwrap();
    // The guest layout is the 32-bit RTL_CRITICAL_SECTION.
    ctx.memory.write(address, [0, u32::MAX, 0, 0, 0, spin]);
}

#[win32_derive::dllexport]
pub fn InitializeCriticalSection(ctx: &mut Context, section: u32) {
    initialize(ctx, section, 0);
}

#[win32_derive::dllexport]
pub fn InitializeCriticalSectionAndSpinCount(ctx: &mut Context, section: u32, spin: u32) -> bool {
    initialize(ctx, section, spin);
    true
}

#[win32_derive::dllexport]
pub fn DeleteCriticalSection(ctx: &mut Context, section: u32) {
    let _guard = ACCESS.lock().unwrap();
    ctx.memory.write(section, [0u32; 6]);
}

fn acquire(ctx: &mut Context, address: u32, wait: bool) -> bool {
    let mut guard = ACCESS.lock().unwrap();
    loop {
        let owner = ctx.memory.read::<u32>(address + 12);
        if owner == 0 || owner == ctx.thread_id {
            let count = ctx.memory.read::<u32>(address + 8) + 1;
            ctx.memory.write(address + 4, count - 1);
            ctx.memory.write(address + 8, count);
            ctx.memory.write(address + 12, ctx.thread_id);
            return true;
        }
        if !wait {
            return false;
        }
        guard = RELEASED.wait(guard).unwrap();
    }
}

#[win32_derive::dllexport]
pub fn EnterCriticalSection(ctx: &mut Context, section: u32) {
    acquire(ctx, section, true);
}

#[win32_derive::dllexport]
pub fn TryEnterCriticalSection(ctx: &mut Context, section: u32) -> bool {
    acquire(ctx, section, false)
}

#[win32_derive::dllexport]
pub fn LeaveCriticalSection(ctx: &mut Context, section: u32) {
    let _guard = ACCESS.lock().unwrap();
    let owner = ctx.memory.read::<u32>(section + 12);
    let count = ctx.memory.read::<u32>(section + 8);
    if owner != ctx.thread_id || count == 0 {
        log::warn!("LeaveCriticalSection: thread does not own {section:#x}");
        return;
    }
    ctx.memory.write(section + 4, count.wrapping_sub(2));
    ctx.memory.write(section + 8, count - 1);
    if count == 1 {
        ctx.memory.write(section + 12, 0u32);
        RELEASED.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime::Memory;

    #[test]
    fn recursive_lock_releases_after_final_leave() {
        let mut ctx = Context {
            cpu: Default::default(),
            thread_handle: 0,
            thread_id: 1,
            memory: Memory::leak_new(0x2000),
            blocks: &[],
            cache: Default::default(),
            recent: [Context::return_from_x86; 4],
        };
        let section = 0x1000;
        InitializeCriticalSection(&mut ctx, section);
        EnterCriticalSection(&mut ctx, section);
        assert!(TryEnterCriticalSection(&mut ctx, section));
        LeaveCriticalSection(&mut ctx, section);

        ctx.thread_id = 2;
        assert!(!TryEnterCriticalSection(&mut ctx, section));
        ctx.thread_id = 1;
        LeaveCriticalSection(&mut ctx, section);

        ctx.thread_id = 2;
        assert!(TryEnterCriticalSection(&mut ctx, section));
        LeaveCriticalSection(&mut ctx, section);
        assert_eq!(ctx.memory.read::<u32>(section + 4), u32::MAX);
    }
}
