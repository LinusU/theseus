use runtime::{Context, Mappings, Memory};

use crate::{
    Ptr,
    dllexport::win32flags,
    heap::Heap,
    kernel32::{self, HANDLE, lock},
};

win32flags! {
    pub struct HEAP_FLAGS {
        const NO_SERIALIZE        = 0x01;
        const GENERATE_EXCEPTIONS = 0x04;
        const ZERO_MEMORY         = 0x08;
        const REALLOC_IN_PLACE_ONLY = 0x10;
    }
}

const HEAP_SEGMENT_SIZE: u32 = 1 << 20;

pub(super) struct PrivateHeap {
    segments: Vec<Heap>,
    growable: bool,
}

impl PrivateHeap {
    fn add_segment(&mut self, mappings: &mut Mappings, limit: u32, size: u32) -> Option<&Heap> {
        let addr = mappings.try_alloc_bounded("private heap".into(), size, limit)?;
        self.segments.push(Heap::new(addr, size));
        self.segments.last()
    }

    fn alloc(&mut self, mem: &mut Memory, mappings: &mut Mappings, size: u32) -> Option<u32> {
        if let Some(address) = self
            .segments
            .iter()
            .find_map(|heap| heap.try_alloc(mem, size))
        {
            return Some(address);
        }
        if !self.growable {
            return None;
        }
        let required = size.checked_add(4)?;
        let limit = mem.bytes.len() as u32;
        if let Some(heap) = self.add_segment(mappings, limit, required.max(HEAP_SEGMENT_SIZE)) {
            return heap.try_alloc(mem, size);
        }
        self.add_segment(mappings, limit, required)?
            .try_alloc(mem, size)
    }
}

fn find_heap(state: &kernel32::State, handle: HANDLE, address: u32) -> Option<&Heap> {
    if handle != 0 && handle == state.process_heap.addr {
        Some(&state.process_heap)
    } else {
        state
            .heaps
            .get(&handle)?
            .segments
            .iter()
            .find(|heap| heap.contains(address))
    }
}

fn alloc(state: &mut kernel32::State, mem: &mut Memory, handle: HANDLE, size: u32) -> Option<u32> {
    if handle != 0 && handle == state.process_heap.addr {
        state.process_heap.try_alloc(mem, size)
    } else {
        state
            .heaps
            .get_mut(&handle)?
            .alloc(mem, &mut state.mappings, size)
    }
}

#[win32_derive::dllexport]
pub fn HeapAlloc(ctx: &mut Context, hHeap: HANDLE, dwFlags: HEAP_FLAGS, dwBytes: u32) -> u32 {
    let Some(addr) = alloc(&mut lock(), &mut ctx.memory, hHeap, dwBytes) else {
        return 0;
    };
    if dwFlags.contains(HEAP_FLAGS::ZERO_MEMORY) {
        ctx.memory[addr..][..dwBytes as usize].fill(0);
    }
    addr
}

#[win32_derive::dllexport]
pub fn HeapCreate(ctx: &mut Context, _options: u32, initial: u32, maximum: u32) -> HANDLE {
    // A maximum of zero permits the heap to grow as allocations arrive.
    let growable = maximum == 0;
    if !growable && initial > maximum {
        return 0;
    }
    let size = if growable {
        // A DLL's CRT heap starts small. Reserve growth segments only when
        // the heap actually runs out of space.
        initial.max(0x1000)
    } else {
        maximum.max(4)
    };
    let mut state = lock();
    let mut heap = PrivateHeap {
        segments: Vec::new(),
        growable,
    };
    let Some(segment) = heap.add_segment(&mut state.mappings, ctx.memory.bytes.len() as u32, size)
    else {
        return 0;
    };
    let handle = segment.addr;
    state.heaps.insert(handle, heap);
    handle
}

#[win32_derive::dllexport]
pub fn HeapDestroy(_ctx: &mut Context, handle: HANDLE) -> bool {
    let mut state = lock();
    let Some(heap) = state.heaps.remove(&handle) else {
        return false;
    };
    for segment in heap.segments {
        state.mappings.release(segment.addr);
    }
    true
}

#[win32_derive::dllexport]
pub fn HeapValidate(ctx: &mut Context, handle: HANDLE, _flags: u32, address: Ptr<()>) -> bool {
    let state = lock();
    if address.addr != 0 || (handle != 0 && handle == state.process_heap.addr) {
        return find_heap(&state, handle, address.addr)
            .is_some_and(|heap| heap.validate(&ctx.memory, address.addr));
    }
    state.heaps.get(&handle).is_some_and(|heap| {
        heap.segments
            .iter()
            .all(|segment| segment.validate(&ctx.memory, 0))
    })
}

#[win32_derive::dllexport]
pub fn HeapSize(ctx: &mut Context, hHeap: HANDLE, dwFlags: u32, lpMem: Ptr<()>) -> u32 {
    if dwFlags != 0 {
        log::warn!("HeapSize flags {dwFlags:x}");
    }
    find_heap(&lock(), hHeap, lpMem.addr)
        .and_then(|heap| heap.allocation_size(&ctx.memory, lpMem.addr))
        .unwrap_or(u32::MAX)
}

#[win32_derive::dllexport]
pub fn HeapFree(ctx: &mut Context, hHeap: HANDLE, dwFlags: u32, lpMem: Ptr<()>) -> bool {
    if dwFlags != 0 {
        log::warn!("HeapFree flags {dwFlags:x}");
    }
    let state = lock();
    let Some(heap) = find_heap(&state, hHeap, lpMem.addr) else {
        return false;
    };
    heap.free(&mut ctx.memory, lpMem.addr);
    true
}

#[win32_derive::dllexport]
pub fn HeapReAlloc(
    ctx: &mut Context,
    handle: HANDLE,
    flags: HEAP_FLAGS,
    address: Ptr<()>,
    size: u32,
) -> u32 {
    let mut state = lock();
    let Some(heap) = find_heap(&state, handle, address.addr) else {
        return 0;
    };
    let in_place = flags.contains(HEAP_FLAGS::REALLOC_IN_PLACE_ONLY);
    let zero = flags.contains(HEAP_FLAGS::ZERO_MEMORY);
    if let Some(out) = heap.try_realloc(&mut ctx.memory, address.addr, size, in_place, zero) {
        return out;
    }
    let Some(old_size) = heap
        .allocation_size(&ctx.memory, address.addr)
        .filter(|_| !in_place)
    else {
        return 0;
    };
    let Some(out) = alloc(&mut state, &mut ctx.memory, handle, size) else {
        return 0;
    };
    let start = address.addr as usize;
    let copy_end = start + size.min(old_size) as usize;
    ctx.memory.bytes.copy_within(start..copy_end, out as usize);
    if zero && size > old_size {
        ctx.memory[(out + old_size)..][..(size - old_size) as usize].fill(0);
    }
    find_heap(&state, handle, address.addr)
        .unwrap()
        .free(&mut ctx.memory, address.addr);
    out
}

win32flags! {
    pub struct GMEM {
        const MOVEABLE    = 0x0002;
        // const NOCOMPACT   = 0x0010;
        // const NODISCARD   = 0x0020;
        const ZEROINIT    = 0x0040;
        // const MODIFY      = 0x0080;
        // const DISCARDABLE = 0x0100;
        // const NOT_BANKED  = 0x1000;
        // const SHARE       = 0x2000;
        // const DDESHARE    = 0x2000;
        // const NOTIFY      = 0x4000;
        // Lots of obsolete flags, ignore them
        const _ = !0;
    }
}

#[win32_derive::dllexport]
pub fn GlobalAlloc(ctx: &mut Context, uFlags: GMEM, dwBytes: u32) -> u32 {
    assert!(!uFlags.contains(GMEM::MOVEABLE));
    let ptr = lock().process_heap.alloc(&mut ctx.memory, dwBytes);
    if uFlags.contains(GMEM::ZEROINIT) {
        ctx.memory[ptr..][..dwBytes as usize].fill(0);
    }
    ptr
}

#[win32_derive::dllexport]
pub fn GlobalFree(ctx: &mut Context, hMem: Ptr<()>) -> u32 {
    lock().process_heap.free(&mut ctx.memory, hMem.addr);
    0 // success
}

// GlobalAlloc only hands out fixed (non-moveable) memory, so handles and
// pointers are the same value.

#[win32_derive::dllexport]
pub fn GlobalLock(_ctx: &mut Context, hMem: u32) -> u32 {
    hMem
}

#[win32_derive::dllexport]
pub fn GlobalUnlock(_ctx: &mut Context, _hMem: u32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn GlobalHandle(_ctx: &mut Context, pMem: u32) -> u32 {
    pMem
}

#[win32_derive::dllexport]
pub fn LocalAlloc(ctx: &mut Context, flags: GMEM, size: u32) -> u32 {
    let Some(address) = lock().process_heap.try_alloc(&mut ctx.memory, size) else {
        super::SetLastError(ctx, 8); // ERROR_NOT_ENOUGH_MEMORY
        return 0;
    };
    if flags.contains(GMEM::ZEROINIT) {
        ctx.memory[address..][..size as usize].fill(0);
    }
    address
}

#[win32_derive::dllexport]
pub fn LocalFree(ctx: &mut Context, address: Ptr<()>) -> u32 {
    if address.addr == 0 {
        return 0;
    }
    let state = lock();
    if state
        .process_heap
        .allocation_size(&ctx.memory, address.addr)
        .is_none()
    {
        super::SetLastError(ctx, 6); // ERROR_INVALID_HANDLE
        return address.addr;
    }
    state.process_heap.free(&mut ctx.memory, address.addr);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn growable_heap_keeps_existing_allocations_in_place() {
        let mut memory = Memory::leak_new(0x4000);
        let mut mappings = Mappings::default();
        mappings.alloc("null page".into(), 0x1000);
        let mut heap = PrivateHeap {
            segments: Vec::new(),
            growable: true,
        };
        heap.add_segment(&mut mappings, 0x4000, 0x1000).unwrap();
        let first = heap.alloc(&mut memory, &mut mappings, 0xffc).unwrap();
        memory.write(first, 42u32);
        mappings.alloc("other allocation".into(), 0x1000);
        let second = heap.alloc(&mut memory, &mut mappings, 8).unwrap();
        assert_eq!(heap.segments.len(), 2);
        assert_eq!(second, 0x3004);
        assert_eq!(memory.read::<u32>(first), 42);
        assert_eq!(
            heap.segments[0].allocation_size(&memory, first),
            Some(0xffc)
        );
        assert_eq!(heap.alloc(&mut memory, &mut mappings, 8), None);
        assert_eq!(mappings.vec().len(), 4);
    }
}
