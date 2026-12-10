use std::collections::HashMap;

use runtime::Context;

use crate::{Ptr, dllexport::win32flags, heap::Heap};

use super::{SetLastError, lock};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_DISCARDED: u32 = 157;
const ERROR_NOT_LOCKED: u32 = 158;
const NO_ERROR: u32 = 0;

#[derive(Default)]
pub(super) struct GlobalMem {
    movable: HashMap<u32, Movable>,
    by_ptr: HashMap<u32, u32>,
    next_handle: u32,
}

#[derive(Default)]
struct Movable {
    ptr: u32,
    size: u32,
    lock: u8,
    discardable: bool,
}

impl GlobalMem {
    fn add(&mut self, object: Movable) -> u32 {
        // Unlike fixed-memory handles, these values are outside guest RAM.
        let handle = self.next_handle.max(0x8000_0000);
        self.next_handle = handle + 1;
        if object.ptr != 0 {
            self.by_ptr.insert(object.ptr, handle);
        }
        self.movable.insert(handle, object);
        handle
    }
}

win32flags! {
    pub struct GMEM {
        const MOVEABLE    = 0x0002;
        const NOCOMPACT   = 0x0010;
        const NODISCARD   = 0x0020;
        const ZEROINIT    = 0x0040;
        const MODIFY      = 0x0080;
        const DISCARDABLE = 0x0100;
        // const NOT_BANKED  = 0x1000;
        // const SHARE       = 0x2000;
        // const DDESHARE    = 0x2000;
        // const NOTIFY      = 0x4000;
        const DISCARDED   = 0x4000;
        const INVALID_HANDLE = 0x8000;
        // Lots of obsolete flags, ignore them
        const _ = !0;
    }
}

fn is_fixed_ptr(heap: &Heap, mem: &runtime::Memory, by_ptr: &HashMap<u32, u32>, ptr: u32) -> bool {
    ptr != 0 && !by_ptr.contains_key(&ptr) && heap.validate(mem, ptr)
}

#[win32_derive::dllexport]
pub fn GlobalAlloc(ctx: &mut Context, uFlags: GMEM, dwBytes: u32) -> u32 {
    let mut state = lock();
    let movable = uFlags.contains(GMEM::MOVEABLE);
    let zeroinit = uFlags.contains(GMEM::ZEROINIT);
    let discardable = uFlags.contains(GMEM::DISCARDABLE);

    if movable {
        if dwBytes == 0 {
            // A zero-size movable allocation is a valid, nonzero discarded
            // handle with no backing storage.
            return state.global_mem.add(Movable {
                discardable,
                ..Default::default()
            });
        }
        let Some(ptr) = state.process_heap.try_alloc(&mut ctx.memory, dwBytes) else {
            SetLastError(ctx, ERROR_NOT_ENOUGH_MEMORY);
            return 0;
        };
        let size = dwBytes;
        if zeroinit {
            ctx.memory[ptr..][..dwBytes as usize].fill(0);
        }
        let obj = Movable {
            ptr,
            size,
            lock: 0,
            discardable,
        };
        state.global_mem.add(obj)
    } else {
        // Fixed memory: the handle is the data pointer.
        // GlobalAlloc(GMEM_FIXED, 0) still returns a valid pointer (Wine
        // allocates a minimum of one byte; LocalAlloc allows 0-size fixed).
        let size = dwBytes.max(1);
        let Some(ptr) = state.process_heap.try_alloc(&mut ctx.memory, size) else {
            SetLastError(ctx, ERROR_NOT_ENOUGH_MEMORY);
            return 0;
        };
        if zeroinit {
            ctx.memory[ptr..][..size as usize].fill(0);
        }
        ptr
    }
}

#[win32_derive::dllexport]
pub fn GlobalFree(ctx: &mut Context, hMem: Ptr<()>) -> u32 {
    let h = hMem.addr;
    if h == 0 {
        // Null-handle no-op, success.
        return 0;
    }
    let mut state = lock();
    if let Some(obj) = state.global_mem.movable.remove(&h) {
        if obj.ptr != 0 {
            state.process_heap.free(&mut ctx.memory, obj.ptr);
            state.global_mem.by_ptr.remove(&obj.ptr);
        }
        return 0;
    }
    if is_fixed_ptr(
        &state.process_heap,
        &ctx.memory,
        &state.global_mem.by_ptr,
        h,
    ) {
        state.process_heap.free(&mut ctx.memory, h);
        return 0;
    }
    SetLastError(ctx, ERROR_INVALID_HANDLE);
    h // failure: return the original handle
}

#[win32_derive::dllexport]
pub fn GlobalLock(ctx: &mut Context, hMem: u32) -> u32 {
    let mut state = lock();
    if let Some(obj) = state.global_mem.movable.get_mut(&hMem) {
        if obj.ptr == 0 {
            SetLastError(ctx, ERROR_DISCARDED);
            return 0;
        }
        // Saturation: incrementing past 255 would wrap to zero and make a
        // locked object look unlocked, so clamp at 255.
        if obj.lock != u8::MAX {
            obj.lock += 1;
        }
        return obj.ptr;
    }
    if is_fixed_ptr(
        &state.process_heap,
        &ctx.memory,
        &state.global_mem.by_ptr,
        hMem,
    ) {
        return hMem;
    }
    SetLastError(ctx, ERROR_INVALID_HANDLE);
    0
}

#[win32_derive::dllexport]
pub fn GlobalUnlock(ctx: &mut Context, hMem: u32) -> bool {
    let mut state = lock();
    if let Some(obj) = state.global_mem.movable.get_mut(&hMem) {
        if obj.lock > 0 {
            obj.lock -= 1;
            if obj.lock > 0 {
                return true;
            }
            // Final unlock: memory object is now unlocked.
            SetLastError(ctx, NO_ERROR);
            return false;
        }
        // Already unlocked.
        SetLastError(ctx, ERROR_NOT_LOCKED);
        return false;
    }
    if is_fixed_ptr(
        &state.process_heap,
        &ctx.memory,
        &state.global_mem.by_ptr,
        hMem,
    ) {
        return true;
    }
    SetLastError(ctx, ERROR_INVALID_HANDLE);
    false
}

#[win32_derive::dllexport]
pub fn GlobalHandle(ctx: &mut Context, pMem: u32) -> u32 {
    let state = lock();
    if let Some(&handle) = state.global_mem.by_ptr.get(&pMem) {
        return handle;
    }
    if is_fixed_ptr(
        &state.process_heap,
        &ctx.memory,
        &state.global_mem.by_ptr,
        pMem,
    ) {
        return pMem;
    }
    SetLastError(ctx, ERROR_INVALID_HANDLE);
    0
}

#[win32_derive::dllexport]
pub fn GlobalSize(ctx: &mut Context, hMem: u32) -> u32 {
    let state = lock();
    if let Some(obj) = state.global_mem.movable.get(&hMem) {
        return obj.size; // discarded objects report zero
    }
    if is_fixed_ptr(
        &state.process_heap,
        &ctx.memory,
        &state.global_mem.by_ptr,
        hMem,
    ) {
        return state
            .process_heap
            .allocation_size(&ctx.memory, hMem)
            .unwrap_or_default();
    }
    SetLastError(ctx, ERROR_INVALID_HANDLE);
    0
}

#[win32_derive::dllexport]
pub fn GlobalFlags(ctx: &mut Context, hMem: u32) -> u32 {
    let state = lock();
    if let Some(obj) = state.global_mem.movable.get(&hMem) {
        // Lock count lives in the low byte; GMEM_DISCARDABLE/DISCARDED in the
        // high byte of the low word. Do not echo the original allocation flags:
        // GMEM_MOVEABLE (0x2) overlaps the lock-count byte.
        let mut flags = obj.lock as u32;
        if obj.discardable {
            flags |= GMEM::DISCARDABLE.bits();
        }
        if obj.ptr == 0 {
            flags |= GMEM::DISCARDED.bits();
        }
        return flags;
    }
    if is_fixed_ptr(
        &state.process_heap,
        &ctx.memory,
        &state.global_mem.by_ptr,
        hMem,
    ) {
        // Fixed objects have a zero lock count and no flags.
        return 0;
    }
    SetLastError(ctx, ERROR_INVALID_HANDLE);
    GMEM::INVALID_HANDLE.bits()
}
