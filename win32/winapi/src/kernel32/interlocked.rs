use std::sync::atomic::{AtomicI32, Ordering};

use runtime::Context;

fn integer(ctx: &mut Context, address: u32) -> &AtomicI32 {
    let offset = address as usize;
    assert!(address >= 0x1000 && address.is_multiple_of(4));
    assert!(ctx.memory.bytes.len().saturating_sub(offset) >= 4);
    // Guest memory is heap-backed and the Win32 API requires a naturally
    // aligned LONG. These operations only access the value atomically.
    let ptr = ctx
        .memory
        .bytes
        .as_mut_ptr()
        .wrapping_add(offset)
        .cast::<i32>();
    assert!(ptr.is_aligned());
    unsafe { AtomicI32::from_ptr(ptr) }
}

#[win32_derive::dllexport]
pub fn InterlockedExchange(ctx: &mut Context, address: u32, value: i32) -> i32 {
    integer(ctx, address).swap(value, Ordering::SeqCst)
}

#[win32_derive::dllexport]
pub fn InterlockedIncrement(ctx: &mut Context, address: u32) -> i32 {
    integer(ctx, address)
        .fetch_add(1, Ordering::SeqCst)
        .wrapping_add(1)
}

#[win32_derive::dllexport]
pub fn InterlockedDecrement(ctx: &mut Context, address: u32) -> i32 {
    integer(ctx, address)
        .fetch_sub(1, Ordering::SeqCst)
        .wrapping_sub(1)
}

#[win32_derive::dllexport]
pub fn InterlockedCompareExchange(
    ctx: &mut Context,
    address: u32,
    exchange: i32,
    comparand: i32,
) -> i32 {
    match integer(ctx, address).compare_exchange(
        comparand,
        exchange,
        Ordering::SeqCst,
        Ordering::SeqCst,
    ) {
        Ok(previous) | Err(previous) => previous,
    }
}
