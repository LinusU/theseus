//! Minimal DirectMusic COM objects.
//!
//! MM2 keeps a global IDirectMusicPerformance pointer and calls into it every
//! frame (PlaySegment, Stop, IsPlaying, ...) even when no music is playing, so
//! the objects have to exist and answer their vtables even though no audio is
//! produced. Every method is a no-op that returns a contract-correct value.
//!
//! Stubs are hand-rolled ContFns rather than #[dllexport] wrappers: they read
//! no argument values, so all that matters for the stdcall contract is popping
//! the right count. `nargs` counts the stack slots for `this` plus the real
//! arguments; the return address is popped on top of that. i64 arguments count
//! as two slots.

use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard},
};

use runtime::{ContFn, Context, Memory};
use zerocopy::FromBytes;

use crate::{
    ddraw::GUID,
    dplayx::{
        IID_IUnknown, IID_NullUnknown, add_blocks, add_ref_object, init_vtable, read_guid,
        register_object, release_object,
    },
    kernel32,
};

const S_OK: u32 = 0;
const S_FALSE: u32 = 1;
const E_POINTER: u32 = 0x8000_4003;
const E_NOINTERFACE: u32 = 0x8000_4002;
const E_FAIL: u32 = 0x8000_4005;
const E_INVALIDARG: u32 = 0x8007_0057;
/// `DMUS_OBJECTDESC::dwValidData` bits (dmusici.h).
const DMUS_OBJ_OBJECT: u32 = 0x1;
const DMUS_OBJ_CLASS: u32 = 0x2;
const DMUS_OBJ_FILENAME: u32 = 0x10;
/// `DMUS_OBJECTDESC` field offsets for the SDK revision MM2 uses:
/// `wszName` is 128 wide chars at +56 and `wszFileName` is 260 at +312.
const DMUS_OBJECTDESC_SIZE: u32 = 0x180;
const DMUS_OBJECTDESC_FILENAME: u32 = 312;
const DMUS_OBJECTDESC_FILENAME_LEN: u32 = 260;
const E_OUTOFMEMORY: u32 = 0x8007_000E;

pub const CLSID_DirectMusicPerformance: GUID = GUID::new(
    0xd2ac_2881,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
pub const CLSID_DirectMusicComposer: GUID = GUID::new(
    0xd2ac_2890,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
pub const CLSID_DirectMusicLoader: GUID = GUID::new(
    0xd2ac_2892,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
pub const CLSID_DirectMusicSegment: GUID = GUID::new(
    0xd2ac_2882,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
pub const CLSID_DirectMusicStyle: GUID = GUID::new(
    0xd2ac_288a,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
pub const CLSID_DirectMusicChordMap: GUID = GUID::new(
    0xd2ac_288f,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
/// The band class lives outside the `d2ac28xx` performance family.
pub const CLSID_DirectMusicBand: GUID = GUID::new(
    0x79ba_9e00,
    0xb6ee,
    0x11d1,
    [0x86, 0xbe, 0x00, 0xc0, 0x4f, 0xbf, 0x8f, 0xef],
);
/// `.dls` downloadables; the game's band references resolve to these.
pub const CLSID_DirectMusicCollection: GUID = GUID::new(
    0x480f_f4b0,
    0x28b2,
    0x11d1,
    [0xbe, 0xf7, 0x00, 0xc0, 0x4f, 0xbf, 0x8f, 0xef],
);

const IID_IDirectMusicObject: GUID = GUID::new(
    0xd2ac_28b5,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const IID_IDirectMusicPerformance: GUID = GUID::new(
    0x07d4_3d03,
    0x6523,
    0x11d2,
    [0x87, 0x1d, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const IID_IDirectMusicPerformance2: GUID = GUID::new(
    0x6fc2_cae0,
    0xbc78,
    0x11d2,
    [0xaf, 0xa6, 0x00, 0xaa, 0x00, 0x24, 0xd8, 0xb6],
);
const IID_IDirectMusic: GUID = GUID::new(
    0x6536_115a,
    0x7b2d,
    0x11d2,
    [0xba, 0x18, 0x00, 0x00, 0xf8, 0x75, 0xac, 0x12],
);
const IID_IDirectMusicLoader: GUID = GUID::new(
    0x2ffa_aca2,
    0x5dca,
    0x11d2,
    [0xaf, 0xa6, 0x00, 0xaa, 0x00, 0x24, 0xd8, 0xb6],
);
const IID_IDirectMusicPort: GUID = GUID::new(
    0x08f2_d8c9,
    0x37c2,
    0x11d2,
    [0xb9, 0xf9, 0x00, 0x00, 0xf8, 0x75, 0xac, 0x12],
);
const IID_IDirectMusicComposer: GUID = GUID::new(
    0xd2ac_28bf,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const IID_IDirectMusicStyle: GUID = GUID::new(
    0xd2ac_28bd,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const IID_IDirectMusicBand: GUID = GUID::new(
    0xd2ac_28c0,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const IID_IDirectMusicChordMap: GUID = GUID::new(
    0xd2ac_28be,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const IID_IDirectMusicSegment: GUID = GUID::new(
    0xf960_29a2,
    0x4282,
    0x11d2,
    [0x87, 0x17, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const IID_IDirectMusicSegment2: GUID = GUID::new(
    0xd388_94d1,
    0xc052,
    0x11d2,
    [0x87, 0x2f, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const IID_IDirectMusicSegment8: GUID = GUID::new(
    0xc678_4488,
    0x41a3,
    0x418f,
    [0xaa, 0x15, 0xb3, 0x50, 0x93, 0xba, 0x42, 0xd4],
);
const IID_IDirectMusicSegmentState: GUID = GUID::new(
    0xa3af_dcc7,
    0xc3ee,
    0x11d1,
    [0xbc, 0xf6, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const IID_IDirectMusicSegmentState8: GUID = GUID::new(
    0xa50e_4730,
    0x0ae4,
    0x48a7,
    [0x98, 0x39, 0xbc, 0xb8, 0xbf, 0x77, 0xd8, 0x90],
);
const IID_IPersist: GUID = GUID::new(
    0x0000_010c,
    0x0000,
    0x0000,
    [0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
const IID_IPersistStream: GUID = GUID::new(
    0x0000_0109,
    0x0000,
    0x0000,
    [0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);
const IID_IDirectMusicTrack: GUID = GUID::new(
    0xf960_29a1,
    0x4282,
    0x11d2,
    [0x87, 0x17, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const IID_IDirectMusicTrack8: GUID = GUID::new(
    0xf960_29a2,
    0x4282,
    0x11d2,
    [0x87, 0x17, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const IID_IDirectMusicCollection: GUID = GUID::new(
    0xd2ac_287c,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const IID_IDirectMusicInstrument: GUID = GUID::new(
    0xd2ac_287d,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const IID_IDirectMusicDownloadedInstrument: GUID = GUID::new(
    0xd2ac_287e,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);

/// `GetTrack`'s wildcard: matches tracks of every class.
const GUID_DirectMusicAllTypes: GUID = GUID::new(
    0xd2ac_2899,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
/// `IsParamSupported`/`SetParam` param GUIDs the game uses to stream a band
/// track's instruments into the performance before `PlaySegment`.
const GUID_Download: GUID = GUID::new(
    0xd2ac_28a7,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);
const GUID_Unload: GUID = GUID::new(
    0xd2ac_28a8,
    0xb39b,
    0x11d1,
    [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
);

/// The GUID the single emulated port reports through `EnumPort` and
/// `GetDefaultPort`; callers pass it back to `IDirectMusic::CreatePort`.
/// Using the Microsoft software synthesizer's CLSID covers games that
/// match on it instead of on `DMUS_PC_SOFTWARESYNTH`.
const GUID_PortSynth: GUID = GUID::new(
    0x58c2_b4d0,
    0x46e7,
    0x11d1,
    [0x89, 0xac, 0x00, 0xa0, 0xc9, 0x05, 0x41, 0x29],
);

/// DMUS_PORTCAPS: fixed fields end at offset 52, then a 128-WCHAR
/// description, for a total of 308 bytes.
const PORTCAPS_FIXED: u32 = 52;
const PORTCAPS_SIZE: u32 = PORTCAPS_FIXED + 128 * 2;

const DMUS_PC_DLS: u32 = 0x1;
const DMUS_PC_SOFTWARESYNTH: u32 = 0x4;
const DMUS_PC_SHAREABLE: u32 = 0x200;
const DMUS_PC_OUTPUTCLASS: u32 = 1;
const DMUS_PORT_USER_MODE_SYNTH: u32 = 1;

/// Serialize the emulated port's DMUS_PORTCAPS. The caller initializes
/// dwSize; fields past the caller's struct size are left alone.
fn fill_zero(memory: &mut Memory, addr: u32, len: u32) {
    let Some(end) = (addr as usize).checked_add(len as usize) else {
        return;
    };
    if let Some(dst) = memory.bytes.get_mut(addr as usize..end) {
        dst.fill(0);
    }
}

fn write_port_caps(ctx: &mut Context, caps: u32) -> u32 {
    if caps == 0 {
        return E_POINTER;
    }
    let Some(size) = crate::Ptr::<u32>::new(caps).read(&ctx.memory) else {
        return E_INVALIDARG;
    };
    if size < PORTCAPS_FIXED || caps as usize + size as usize > ctx.memory.bytes.len() {
        return E_INVALIDARG;
    }
    let write = size.min(PORTCAPS_SIZE);
    fill_zero(&mut ctx.memory, caps, write);
    ctx.memory.write::<u32>(
        caps + 4,
        DMUS_PC_DLS | DMUS_PC_SOFTWARESYNTH | DMUS_PC_SHAREABLE,
    );
    ctx.memory.write::<GUID>(caps + 8, GUID_PortSynth);
    ctx.memory.write::<u32>(caps + 24, DMUS_PC_OUTPUTCLASS);
    ctx.memory
        .write::<u32>(caps + 28, DMUS_PORT_USER_MODE_SYNTH);
    ctx.memory.write::<u32>(caps + 32, 4 * 1024 * 1024); // dwMemorySize
    ctx.memory.write::<u32>(caps + 36, 32); // dwMaxChannelGroups
    ctx.memory.write::<u32>(caps + 40, 128); // dwMaxVoices
    ctx.memory.write::<u32>(caps + 44, 32); // dwMaxAudioChannels
    // dwEffectFlags at 48 stays zero: the emulated port has no effects.
    if write >= PORTCAPS_SIZE {
        // MM2 matches on this exact name when looking for the software synth.
        let desc = "Microsoft Synthesizer";
        for (i, unit) in desc.encode_utf16().chain(std::iter::once(0)).enumerate() {
            ctx.memory
                .write::<u16>(caps + PORTCAPS_FIXED + i as u32 * 2, unit);
        }
    }
    S_OK
}

/// A no-op COM method returning S_OK.
macro_rules! stub {
    ($name:ident, $nargs:expr) => {
        stub!($name, $nargs, S_OK);
    };
    ($name:ident, $nargs:expr, $ret:expr) => {
        #[allow(non_snake_case)]
        pub fn $name(ctx: &mut Context) -> runtime::Cont {
            let return_addr = ctx.memory.read::<u32>(ctx.cpu.regs.esp);
            log::debug!("dmusic {} (ret={return_addr:#x})", stringify!($name));
            ctx.cpu.regs.eax = $ret;
            ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add((1 + $nargs) * 4);
            ctx.indirect(return_addr)
        }
    };
}

/// A no-op COM method that also writes zero to the pointer in param `k`
/// (params are counted with `this` = 0).
macro_rules! stub_out {
    ($name:ident, $nargs:expr, $k:expr) => {
        stub_out!($name, $nargs, $k, S_OK, u32);
    };
    ($name:ident, $nargs:expr, $k:expr, $ret:expr) => {
        stub_out!($name, $nargs, $k, $ret, u32);
    };
    ($name:ident, $nargs:expr, $k:expr, $ret:expr, u64) => {
        #[allow(non_snake_case)]
        pub fn $name(ctx: &mut Context) -> runtime::Cont {
            let esp = ctx.cpu.regs.esp;
            let return_addr = ctx.memory.read::<u32>(esp);
            let out = ctx.memory.read::<u32>(esp.wrapping_add(($k + 1) * 4));
            let mut ret = $ret;
            if out != 0
                && crate::Ptr::<u64>::new(out)
                    .write(&mut ctx.memory, 0)
                    .is_none()
            {
                ret = E_POINTER;
            }
            log::debug!("dmusic {} (ret={return_addr:#x})", stringify!($name));
            ctx.cpu.regs.eax = ret;
            ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add((1 + $nargs) * 4);
            ctx.indirect(return_addr)
        }
    };
    ($name:ident, $nargs:expr, $k:expr, $ret:expr, u32) => {
        #[allow(non_snake_case)]
        pub fn $name(ctx: &mut Context) -> runtime::Cont {
            let esp = ctx.cpu.regs.esp;
            let return_addr = ctx.memory.read::<u32>(esp);
            let out = ctx.memory.read::<u32>(esp.wrapping_add(($k + 1) * 4));
            let mut ret = $ret;
            if out != 0
                && crate::Ptr::<u32>::new(out)
                    .write(&mut ctx.memory, 0)
                    .is_none()
            {
                ret = E_POINTER;
            }
            log::debug!("dmusic {} (ret={return_addr:#x})", stringify!($name));
            ctx.cpu.regs.eax = ret;
            ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add((1 + $nargs) * 4);
            ctx.indirect(return_addr)
        }
    };
}

/// Allocate a bare COM object: one u32 pointing at the given vtable.
fn new_object(ctx: &mut Context, vtable: u32) -> Option<u32> {
    if vtable == 0 {
        return None;
    }
    let kernel32 = kernel32::lock();
    let addr = kernel32.process_heap.try_alloc(&mut ctx.memory, 4)?;
    drop(kernel32);
    ctx.memory.write(addr, vtable);
    register_object(addr);
    Some(addr)
}

/// Object address -> document key, for every doc-linked object.
static DOC_OBJS: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

/// Document key -> live object count sharing it. A document is dropped only
/// when its last sibling is released, not when the object that happened to
/// be created first dies.
static DOC_REFS: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

/// Allocate a doc-linked COM object: `{vtable, doc}`. The document key at
/// +4 is the address of the root object whose loaded data every sibling
/// interface shares (`doc = 0` keys the document to the object itself).
fn new_doc_object(ctx: &mut Context, vtable: u32, doc: u32) -> Option<u32> {
    if vtable == 0 {
        return None;
    }
    let kernel32 = kernel32::lock();
    let addr = kernel32.process_heap.try_alloc(&mut ctx.memory, 8)?;
    drop(kernel32);
    ctx.memory.write(addr, vtable);
    let key = if doc == 0 { addr } else { doc };
    ctx.memory.write::<u32>(addr + 4, key);
    let mut objs = DOC_OBJS.lock().unwrap_or_else(|e| e.into_inner());
    let mut refs = DOC_REFS.lock().unwrap_or_else(|e| e.into_inner());
    if doc != 0 && !objs.contains_key(&key) {
        // The aggregate root is a plain object (a `dmusic_obj` carries a
        // class GUID at +4, not a doc link) — join it so its release drops
        // the shared count like a sibling's.
        objs.insert(key, key);
        *refs.entry(key).or_insert(0) += 1;
    }
    objs.insert(addr, key);
    *refs.entry(key).or_insert(0) += 1;
    drop(refs);
    drop(objs);
    register_object(addr);
    Some(addr)
}

/// Read the document key stored in a doc-linked object's +4 field,
/// defaulting to the object's own address when the field is unreadable.
fn doc_of(ctx: &Context, this: u32) -> u32 {
    crate::Ptr::<u32>::new(this.wrapping_add(4))
        .read(&ctx.memory)
        .unwrap_or(this)
}

/// Shared `AddRef(this)` for the stub objects.
#[allow(non_snake_case)]
pub fn AddRef_stub(ctx: &mut Context) -> runtime::Cont {
    let esp = ctx.cpu.regs.esp;
    let return_addr = ctx.memory.read::<u32>(esp);
    let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
    ctx.cpu.regs.eax = add_ref_object(this);
    ctx.cpu.regs.esp = esp.wrapping_add(2 * 4);
    ctx.indirect(return_addr)
}

/// Shared `Release(this)`: frees the heap block on the last reference.
#[allow(non_snake_case)]
pub fn Release_stub(ctx: &mut Context) -> runtime::Cont {
    let esp = ctx.cpu.regs.esp;
    let return_addr = ctx.memory.read::<u32>(esp);
    let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
    let remaining = release_object(this);
    if remaining == 0 {
        SEG_MOTIF
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&this);
        SEG_REPEATS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&this);
        // Drop this object's share of its aggregate's document; the document
        // dies only when the last sibling releases.
        if let Some(key) = DOC_OBJS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&this)
        {
            let mut refs = DOC_REFS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(count) = refs.get_mut(&key) {
                *count -= 1;
                if *count == 0 {
                    refs.remove(&key);
                    drop(refs);
                    docs().remove(&key);
                }
            }
        }
        // Never recycle an address that is a live document key: a new
        // aggregate rooted there would inherit this document.
        let key_live = DOC_REFS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&this);
        if !key_live {
            kernel32::lock().process_heap.free(&mut ctx.memory, this);
        }
    }
    ctx.cpu.regs.eax = remaining;
    ctx.cpu.regs.esp = esp.wrapping_add(2 * 4);
    ctx.indirect(return_addr)
}

/// Build a guest vtable once per interface and register its stubs.
macro_rules! vtable {
    ($static_name:ident, $get:ident, $base:expr, [ $( $func:expr ),* $(,)? ]) => {
        static mut $static_name: u32 = 0;
        #[allow(static_mut_refs)]
        pub fn $get(ctx: &mut Context) -> u32 {
            unsafe {
                if $static_name == 0 {
                    let funcs: &[ContFn] = &[$( $func ),*];
                    let mut kernel32 = kernel32::lock();
                    if let Some((addr, blocks)) =
                        init_vtable(ctx, &mut kernel32.process_heap, $base, funcs)
                    {
                        $static_name = addr;
                        drop(kernel32);
                        add_blocks(ctx, blocks);
                    }
                }
                $static_name
            }
        }
    };
}

fn iid_matches(iid: &GUID, known: &[GUID]) -> bool {
    iid == &IID_IUnknown || iid == &IID_NullUnknown || known.contains(iid)
}

/// Shared CoCreateInstance body for the stub objects: check `riid` against
/// `iids`, build a bare object on `get_vtable`'s vtable, and hand it back
/// through `ppv`.
fn create(
    ctx: &mut Context,
    riid: u32,
    ppv: u32,
    iids: &[GUID],
    get_vtable: fn(&mut Context) -> u32,
) -> u32 {
    if !crate::ddraw::guest_range(ctx, ppv, 4) {
        return E_POINTER;
    }
    let ppv = crate::Ptr::<u32>::new(ppv);
    let iid = match read_guid(ctx, riid) {
        Some(iid) => iid,
        None => {
            if ppv.write(&mut ctx.memory, 0).is_none() {
                return E_POINTER;
            }
            return E_NOINTERFACE;
        }
    };
    if !iid_matches(&iid, iids) {
        if ppv.write(&mut ctx.memory, 0).is_none() {
            return E_POINTER;
        }
        return E_NOINTERFACE;
    }
    let vtable = get_vtable(ctx);
    let Some(obj) = new_object(ctx, vtable) else {
        if ppv.write(&mut ctx.memory, 0).is_none() {
            return E_POINTER;
        }
        return E_OUTOFMEMORY;
    };
    if ppv.write(&mut ctx.memory, obj).is_none() {
        return E_POINTER;
    }
    S_OK
}

/// `create` for the doc-linked objects (`music_object`, `persist_stream`,
/// `segment`): the body gains the document key the sibling interfaces of
/// one loaded object share. `doc = 0` makes the object its own document.
fn create_doc(
    ctx: &mut Context,
    riid: u32,
    ppv: u32,
    iids: &[GUID],
    get_vtable: fn(&mut Context) -> u32,
    doc: u32,
) -> u32 {
    if !crate::ddraw::guest_range(ctx, ppv, 4) {
        return E_POINTER;
    }
    let ppv = crate::Ptr::<u32>::new(ppv);
    let iid = match read_guid(ctx, riid) {
        Some(iid) => iid,
        None => {
            if ppv.write(&mut ctx.memory, 0).is_none() {
                return E_POINTER;
            }
            return E_NOINTERFACE;
        }
    };
    if !iid_matches(&iid, iids) {
        if ppv.write(&mut ctx.memory, 0).is_none() {
            return E_POINTER;
        }
        return E_NOINTERFACE;
    }
    let vtable = get_vtable(ctx);
    let Some(obj) = new_doc_object(ctx, vtable, doc) else {
        if ppv.write(&mut ctx.memory, 0).is_none() {
            return E_POINTER;
        }
        return E_OUTOFMEMORY;
    };
    if ppv.write(&mut ctx.memory, obj).is_none() {
        return E_POINTER;
    }
    S_OK
}

/// `alloc_to` for a doc-linked object (`segment::create_direct`).
fn alloc_doc_to(ctx: &mut Context, ppv: u32, get_vtable: fn(&mut Context) -> u32, doc: u32) -> u32 {
    if !crate::ddraw::guest_range(ctx, ppv, 4) {
        return E_POINTER;
    }
    let out = crate::Ptr::<u32>::new(ppv);
    let vtable = get_vtable(ctx);
    let Some(obj) = new_doc_object(ctx, vtable, doc) else {
        if out.write(&mut ctx.memory, 0).is_none() {
            return E_POINTER;
        }
        return E_OUTOFMEMORY;
    };
    if out.write(&mut ctx.memory, obj).is_none() {
        return E_POINTER;
    }
    S_OK
}

/// A track entry parsed out of a `DMSG` document's `LIST trkl`.
struct DocTrack {
    /// `trkh` `guidClassID` — the track's CLSID.
    clsid: GUID,
    /// `trkh` `dwGroupBits`.
    group: u32,
    /// `trkh` `dwPosition`.
    #[allow(dead_code)]
    position: u32,
    /// Byte range of the track's `RIFF DMTK` chunk within `Doc::data`.
    data_off: usize,
    data_len: usize,
    /// Style track: the `.sty` file the `sttr`/`strf`/`DMRF` ref names.
    style_file: Option<String>,
}

/// One `art1` connection block (DLS Level 1 articulation): source,
/// control, destination, and a 16.16-fixed-point scale whose unit depends
/// on the destination (TCENT timecents, PCENT pitch cents, GCENT
/// centibels, PERCENT hundredths of a percent).
#[derive(Clone)]
struct DlsConn {
    src: u16,
    ctl: u16,
    dst: u16,
    scale: i32,
}

/// One `LIST rgn ` entry inside a DLS instrument: where a note lands and
/// which pooled wave plays it.
#[derive(Clone)]
struct DlsRegion {
    /// `rgnh` key range, low/high MIDI note numbers.
    key_lo: u16,
    key_hi: u16,
    /// `rgnh` velocity range.
    vel_lo: u16,
    vel_hi: u16,
    /// `rgnh` options + key group.
    options: u16,
    key_group: u16,
    /// `wsmp` tuning fields.
    unity_note: u16,
    fine_tune: i16,
    attenuation: i32,
    /// `wsmp` sample loop `(start, length)` when present.
    wave_loop: Option<(u32, u32)>,
    /// `wlnk` `ulTableIndex` — the `ptbl` cue index for the wave.
    wave_index: u32,
    /// `LIST lart` connection blocks scoped to this region.
    art: Vec<DlsConn>,
}

/// One `LIST ins ` entry of a `RIFF DLS ` document: the bank/program the
/// band references plus the regions a synthesizer would need.
struct DlsInstrument {
    /// `insh` `ulBank`.
    bank: u32,
    /// `insh` `ulInstrument` — the program number.
    program: u32,
    /// `LIST lrgn` regions.
    regions: Vec<DlsRegion>,
    /// `LIST lart` connection blocks applying to every region.
    art: Vec<DlsConn>,
    /// `INFO`/`INAM` display name.
    name: String,
}

/// One `LIST wave` entry of the `wvpl` wave pool.
struct DlsWave {
    /// The `ptbl` cue index — what a region's `wlnk` `ulTableIndex` selects.
    /// Read once a synthesis path consumes downloaded instruments.
    #[allow(dead_code)]
    table_index: u32,
    /// `fmt ` fields: channels, sample rate, bits per sample.
    channels: u16,
    rate: u32,
    bits: u16,
    /// `wsmp` loop `(start, length)` in samples, when present.
    wave_loop: Option<(u32, u32)>,
    /// `wsmp` `lAttenuation` — 1/65536 dB; negative values attenuate.
    atten: i32,
    /// Byte range of the PCM payload (`data` chunk) within `Doc::data`.
    data_off: usize,
    data_len: usize,
}

/// One `note` record of a style `LIST part` — the `DMUS_IO_STYLENOTE`
/// fields a sequencer needs.
struct StyNote {
    /// `mtGridStart` — grid position inside the part's measure grid.
    grid_start: i32,
    /// `dwVariation` — bitmask of which of the part's 32 variations
    /// (bit `v-1`) this note belongs to.
    variation: u32,
    /// `mtDuration` in music ticks (768 per quarter note).
    duration: i32,
    /// `nTimeOffset` — tick offset applied to `mtGridStart` at play time.
    time_offset: i16,
    /// `wMusicValue` — in chord modes a packed `octave:chord pos:scale
    /// pos:accidental` nibble tuple; in fixed modes a raw MIDI note.
    music_value: u16,
    /// `bVelocity`.
    velocity: u8,
    /// `bPlayModeFlags` — `DMUS_PLAYMODE_*` override; `NONE` means the
    /// part's mode applies.
    playmode: u8,
}

/// One `crve` record of a style `LIST part` — the DX7-era
/// `DMUS_IO_STYLECURVE` (28 bytes, no `wParamType`/`wMergeIndex`).
struct StyCurve {
    /// `mtGridStart` — grid position inside the part's measure grid.
    grid_start: i32,
    /// `dwVariation` — bitmask of which variations this curve plays on.
    variation: u32,
    /// `mtDuration` in music ticks (ramp length; 1 = step).
    duration: i32,
    /// `mtResetDuration` in music ticks after the curve ends.
    reset_duration: i32,
    /// `nTimeOffset` — tick offset applied to `mtGridStart`.
    time_offset: i16,
    /// `nStartValue`/`nEndValue`/`nResetValue` — 14-bit values.
    start: i16,
    end: i16,
    reset: i16,
    /// `bEventType` — `DMUS_CURVET_*`: 3 pitch bend, 4 MIDI CC.
    etype: u8,
    /// `bCurveShape` — ramp shape; unused (ramps are rare).
    #[allow(dead_code)]
    shape: u8,
    /// `bCCData` — controller number for `DMUS_CURVET_CCCURVE`.
    cc: u8,
    /// `bFlags` — `DMUS_CURVE_RESET` (bit 0) sends `nResetValue`.
    flags: u8,
}

/// A `LIST part` of a `RIFF DMST` document: `prth` id + `note` list.
struct StyPart {
    /// `prth` `guidPartID` — patterns reference parts by this id.
    id: GUID,
    /// `prth` `wNbrMeasures`.
    measures: u16,
    /// `prth` timesig `bBeatsPerMeasure`.
    beats: u8,
    /// `prth` timesig `wGridsPerBeat` — the note grid unit.
    grids_per_beat: u16,
    /// `prth` `bPlayModeFlags` — the part's `DMUS_PLAYMODE_*` mode.
    playmode: u8,
    /// `prth` `bInvertUpper`/`bInvertLower` — the part's no-inversion
    /// zone: notes resolving outside it fold by octaves when the
    /// subchord's inversion-point mask allows (see `inversion_fold`).
    /// `127`/`0` spans all of MIDI, i.e. inversion disabled.
    invert_upper: u8,
    invert_lower: u8,
    /// `note` records.
    notes: Vec<StyNote>,
    /// `crve` records — per-channel automation (bend/CC) the part runs.
    curves: Vec<StyCurve>,
}

/// A `prfc` inside a pattern's `LIST pref`.
struct StyPartRef {
    /// `guidPartID` of the `LIST part` to play.
    part_id: GUID,
    /// `dwPChannel` (DX8 field) or `wLogicalPartID` for DX7-era refs.
    pchannel: u32,
    /// `bVariationLockID` — parts sharing a nonzero lock id pick the same
    /// variation index.
    lock: u8,
    /// `bSubChordLevel` — which chord-track subchords this part hears.
    level: u8,
    /// `bRandomVariation` — `DMUS_VARIATIONT_*` selection mode per lap.
    variation_mode: u8,
}

/// A `LIST pttn` of a style: name, length, and the parts it schedules.
struct StyPattern {
    /// `UNAM` display name.
    name: String,
    /// `ptnh` `wNbrMeasures`.
    measures: u16,
    /// `ptnh` `wEmbellishment` (fill/break/intro/end/motif).
    embellishment: u16,
    /// `ptnh` `bGrooveBottom`/`bGrooveTop` — the groove levels this
    /// pattern covers.
    groove_bottom: u8,
    groove_top: u8,
    /// `ptnh` timesig `bBeatsPerMeasure` × `wGridsPerBeat`: grids in a
    /// measure of this pattern.
    measure_grids: u32,
    /// `ptnh` timesig `wGridsPerBeat` — grid units per beat.
    grids_per_beat: u16,
    /// The pattern carries `mtfs` motif settings — `GetMotif` returns these.
    motif: bool,
    /// `pref`/`prfc` part references.
    parts: Vec<StyPartRef>,
}

/// A `crdb` subchord (`DMUS_IO_SUBCHORD`): the interval masks and roots a
/// `wMusicValue` resolves against.
#[derive(Clone)]
struct SegSubChord {
    /// `dwChordPattern` — set bits are chord-tone semitones above the root.
    chord_pat: u32,
    /// `dwScalePattern` — set bits are scale tones above the scale root.
    scale_pat: u32,
    /// `dwInversionPoints` — the semitone positions (relative to
    /// `scale_root`, over two octaves) where a note may invert.
    inversion_pts: u32,
    /// `dwLevels` — bitmask of subchord levels this subchord serves.
    levels: u32,
    /// `bChordRoot`.
    chord_root: u8,
    /// `bScaleRoot`.
    scale_root: u8,
}

/// One `crdb` chord record: in force from `time` until the next chord.
struct SegChord {
    /// `mtTime` in music ticks (768 per beat).
    time: i32,
    /// `wszName` — diagnostic only.
    #[allow(dead_code)]
    name: String,
    /// `SubChordList` — parts pick subchords by level bit.
    subs: Vec<SegSubChord>,
}

/// One `cmnd` groove command (`DMUS_IO_COMMAND` with
/// `DMUS_COMMANDT_GROOVE`): sets the groove level at `time`.
struct SegCmd {
    /// `mtTime` in music ticks.
    time: i32,
    /// `bGrooveLevel`.
    groove: u8,
    /// `bGrooveRange` — widens the pattern match past `groove`.
    range: u8,
}

/// A `seqt`/`evtl` note (`DMUS_IO_SEQ_ITEM` with a note-on status): a raw
/// MIDI event at an absolute segment tick.
struct SegEvent {
    /// `mtTime` in music ticks.
    tick: i32,
    /// `mtDuration` in music ticks.
    dur: i32,
    /// `dwPChannel` — the band channel the note plays on.
    pchannel: u32,
    /// `bByte1` — MIDI pitch.
    pitch: u8,
    /// `bByte2` — velocity.
    vel: u8,
}

/// `DMUS_PLAYMODE_*` bits carried by part headers and note records.
const PM_KEY_ROOT: u8 = 1;
const PM_CHORD_ROOT: u8 = 2;
const PM_SCALE_INT: u8 = 4;
const PM_CHORD_INT: u8 = 8;
/// `DMUS_PLAYMODE_NONE` — the note inherits its part's mode.
const PM_NONE: u8 = 16;

/// The performance default when a segment carries no chord track: a C
/// major triad in a C major scale.
const DEFAULT_SUBCHORD: SegSubChord = SegSubChord {
    chord_pat: 0x91,
    scale_pat: 0x00ab_5ab5,
    inversion_pts: 0x00ff_ffff,
    levels: u32::MAX,
    chord_root: 0,
    scale_root: 0,
};

/// Semitone offsets of the set bits of a 24-bit chord/scale pattern.
fn pattern_tones(pat: u32) -> ([i32; 24], usize) {
    let mut tones = [0i32; 24];
    let mut n = 0;
    for bit in 0..24 {
        if pat >> bit & 1 == 1 {
            tones[n] = bit;
            n += 1;
        }
    }
    (tones, n)
}

/// The `degree`-th tone of the two-octave `scale` pattern (set-bit
/// positions), extended by whole octaves past the pattern's span.
fn scale_tone(scale: u32, degree: i32) -> i32 {
    let (tones, n) = pattern_tones(scale);
    if n == 0 {
        return degree.max(0);
    }
    if degree >= 0 && (degree as usize) < n {
        return tones[degree as usize];
    }
    let per_oct = tones[..n].iter().take_while(|&&t| t < 12).count().max(1) as i32;
    12 * degree.div_euclid(per_oct) + tones[degree.rem_euclid(per_oct) as usize]
}

/// Resolve a `wMusicValue` into a MIDI pitch under `mode` against `sub` —
/// the DirectMusic music-value transposition. In chord modes the value
/// packs four nibbles `[octave][chord pos][scale pos][accidental]`; the
/// chord position names a chord tone and the scale position walks scale
/// steps up from that tone's scale degree (past the chord's top tone,
/// scale-interval modes fold the position into degrees directly — chord
/// tones sit on every other degree in a tertian chord). In fixed modes
/// the value is a raw MIDI note transposed by the chosen root. `None`
/// when the note sits above the chord in a chord-only mode — DirectMusic
/// drops such notes.
fn music_value_pitch(mv: u16, mode: u8, sub: &SegSubChord) -> Option<i32> {
    if mode & (PM_SCALE_INT | PM_CHORD_INT) == 0 {
        let base = if mode & PM_CHORD_ROOT != 0 {
            sub.chord_root as i32
        } else if mode & PM_KEY_ROOT != 0 {
            sub.scale_root as i32
        } else {
            0
        };
        return Some(base + mv as i32);
    }
    // Octave is the note's octave number; 0xe/0xf encode -2/-1.
    let oct = (mv >> 12) as i32;
    let oct = if oct > 13 { oct - 16 } else { oct };
    let cp = ((mv >> 8) & 0xf) as i32;
    let sp = ((mv >> 4) & 0xf) as i32;
    let acc = (mv & 0xf) as i32;
    let acc = if acc > 7 { acc - 16 } else { acc };
    let (chord, nchord) = pattern_tones(sub.chord_pat);
    let (scale, nscale) = pattern_tones(sub.scale_pat);
    if nscale == 0 {
        return None;
    }
    let degree = if mode & PM_CHORD_INT != 0 && (cp as usize) < nchord {
        // The chord tone's own scale degree, then `sp` scale steps up.
        let tone = sub.chord_root as i32 - sub.scale_root as i32 + chord[cp as usize];
        scale[..nscale]
            .iter()
            .position(|&s| s == tone)
            .unwrap_or_else(|| scale[..nscale].partition_point(|&s| s < tone)) as i32
            + sp
    } else if mode & PM_SCALE_INT != 0 {
        2 * cp + sp
    } else {
        return None;
    };
    Some(12 * oct + sub.scale_root as i32 + scale_tone(sub.scale_pat, degree) + acc)
}

/// Fold `pitch` into the part's no-inversion zone `[lower, upper]` — the
/// `prth` `bInvertLower`/`bInvertUpper` bounds. Per the DirectMusic
/// inversion model (a per-part no-inversion zone plus the subchord's
/// `dwInversionPoints` mask), a note resolved outside the zone transposes
/// by octaves until it fits, but only when an allowed inversion point —
/// a set mask bit at a crossed semitone position relative to
/// `scale_root` — exists between the exceeded bound and the note;
/// otherwise the zone expands over the disallowed points and the note
/// plays as resolved.
fn inversion_fold(pitch: i32, lower: u8, upper: u8, sub: &SegSubChord) -> i32 {
    let (lower, upper) = (lower as i32, upper as i32);
    if upper < lower || (lower..=upper).contains(&pitch) {
        return pitch;
    }
    let (lo, hi) = if pitch > upper {
        (upper + 1, pitch)
    } else {
        (pitch, lower - 1)
    };
    let legal = (lo..=hi).any(|x| {
        let pos = (x - sub.scale_root as i32).rem_euclid(24);
        sub.inversion_pts >> pos & 1 == 1
    });
    if !legal {
        return pitch;
    }
    let mut p = pitch;
    if pitch > upper {
        while p > upper && p - 12 >= lower {
            p -= 12;
        }
    } else {
        while p < lower && p + 12 <= upper {
            p += 12;
        }
    }
    if !(lower..=upper).contains(&p) {
        pitch
    } else {
        p
    }
}

/// The subchord a part at `level` hears at `tick`: the chord active then,
/// merged over the subchords serving that level. Segments without a
/// chord track resolve against `DEFAULT_SUBCHORD`.
fn active_subchord(chords: &[SegChord], tick: i32, level: u8) -> SegSubChord {
    let bit = 1u32 << level.min(31);
    let chord = chords
        .iter()
        .rev()
        .find(|c| c.time <= tick)
        .or_else(|| chords.first());
    let mut merged: Option<SegSubChord> = None;
    for s in chord.map(|c| c.subs.as_slice()).unwrap_or(&[]) {
        if s.levels & bit == 0 {
            continue;
        }
        merged = Some(match merged {
            None => s.clone(),
            Some(mut m) => {
                m.chord_pat |= s.chord_pat;
                m.scale_pat |= s.scale_pat;
                m.inversion_pts |= s.inversion_pts;
                m
            }
        });
    }
    merged
        .or_else(|| chord.and_then(|c| c.subs.first().cloned()))
        .unwrap_or_else(|| DEFAULT_SUBCHORD.clone())
}

/// A loaded DirectMusic document: the raw RIFF chunk bytes `Load` consumed
/// plus the segment header fields sibling interfaces report back.
#[derive(Default)]
struct Doc {
    /// The chunk payload, starting at the `RIFF`/`LIST` tag.
    data: Vec<u8>,
    /// `segh` `mtLength` (music ticks) for `DMSG` documents, else 0.
    length: u32,
    /// `segh` `dwRepeats` for `DMSG` documents, else 0.
    repeats: u32,
    /// `segh` `mtPlayStart` (music ticks) — where the segment begins.
    play_start: u32,
    /// `segh` `mtLoopStart`/`mtLoopEnd` (music ticks) — the looping
    /// range; `loop_end` 0 means loop the whole segment.
    loop_start: u32,
    loop_end: u32,
    /// `styh` `dblTempo` for `DMST` documents, else 0.
    tempo: f64,
    /// `tetr` tempo items `(mtTime, bpm)` of a `DMSG` document, sorted —
    /// a segment can ramp tempo mid-song.
    tempos: Vec<(i32, f64)>,
    /// Tracks parsed out of the `LIST trkl` list.
    tracks: Vec<DocTrack>,
    /// Instruments parsed out of a `RIFF DLS ` document's `LIST lins`.
    instruments: Vec<DlsInstrument>,
    /// Wave pool entries of a `RIFF DLS ` document.
    waves: Vec<DlsWave>,
    /// Parts parsed out of a `RIFF DMST` document's `LIST part` lists.
    parts: Vec<StyPart>,
    /// Patterns parsed out of a `RIFF DMST` document's `LIST pttn` lists.
    patterns: Vec<StyPattern>,
    /// Chords parsed out of a chord track's `LIST cord` (`crdb` records),
    /// ordered by `mtTime`.
    chords: Vec<SegChord>,
    /// Groove commands parsed out of a command track's `cmnd` chunk,
    /// ordered by `mtTime`.
    commands: Vec<SegCmd>,
    /// Raw MIDI notes parsed out of a sequence track's `evtl` chunk,
    /// ordered by `mtTime`.
    seq: Vec<SegEvent>,
}

/// Documents keyed by the root object's interface address.
static DOCS: Mutex<BTreeMap<u32, Doc>> = Mutex::new(BTreeMap::new());

fn docs() -> MutexGuard<'static, BTreeMap<u32, Doc>> {
    DOCS.lock().unwrap_or_else(|e| e.into_inner())
}

/// `MAKE_DMHRESULTERROR` — FACILITY_DIRECTMUSIC (0x417) + DMUS_ERRBASE
/// (0x1000) + the error code.
const fn dmus_e(code: u32) -> u32 {
    0x8417_1000 | code
}
/// `GetTrack` returns this when no track matches the query.
const DMUS_E_NOT_FOUND: u32 = dmus_e(0x0161);
/// `GetParam` on a track stub reports params it does not hold this way.
const DMUS_E_GET_UNSUPPORTED: u32 = dmus_e(0x0124);

/// `IStream::Read` — vtable index 3 (IUnknown x3, then ISequentialStream).
const ISTREAM_READ: u32 = 0xC;

/// Read exactly one top-level RIFF/LIST chunk from an IStream through its
/// `Read` vtable slot — the unit `IPersistStream::Load` consumes. Streams
/// that do not start with a chunk tag are drained to EOF instead. Bounded
/// so a bogus size cannot starve the host.
fn read_stream_chunk(ctx: &mut Context, pstm: u32) -> Vec<u8> {
    const CHUNK: u32 = 0x1_0000;
    const CAP: usize = 64 * 1024 * 1024;
    if pstm < 0x1000 {
        return Vec::new();
    }
    let Some(vtable) = crate::Ptr::<u32>::new(pstm).read(&ctx.memory) else {
        return Vec::new();
    };
    let Some(read_addr) =
        crate::Ptr::<u32>::new(vtable.wrapping_add(ISTREAM_READ)).read(&ctx.memory)
    else {
        return Vec::new();
    };
    // `ctx.indirect` on an unregistered address halts the run; only call
    // into a block the translation actually produced.
    if ctx
        .blocks
        .binary_search_by_key(&read_addr, |(addr, _)| *addr)
        .is_err()
    {
        return Vec::new();
    }
    let scratch = {
        let kernel32 = kernel32::lock();
        let addr = kernel32.process_heap.try_alloc(&mut ctx.memory, CHUNK + 4);
        drop(kernel32);
        addr
    };
    let Some(scratch) = scratch else {
        return Vec::new();
    };
    let pcb = scratch + CHUNK;
    let mut out = Vec::new();
    let mut want = 0u32; // 0 = header probe first
    loop {
        let ask = if want == 0 {
            12
        } else {
            want.saturating_sub(out.len() as u32).min(CHUNK)
        };
        if ask == 0 {
            break;
        }
        ctx.memory.write::<u32>(pcb, 0);
        let read_fn = ctx.indirect(read_addr);
        ctx.call32_x86(read_fn, vec![pstm, scratch, ask, pcb]);
        let hr = ctx.cpu.regs.eax;
        let got = ctx.memory.read::<u32>(pcb).min(ask);
        if got == 0 {
            break;
        }
        let start = scratch as usize;
        let end = start + got as usize;
        out.extend_from_slice(&ctx.memory.bytes[start..end]);
        if want == 0 && out.len() >= 12 {
            let id = &out[0..4];
            let size = u32::from_le_bytes(out[4..8].try_into().unwrap());
            want = if id == b"RIFF" || id == b"LIST" {
                // Chunks are word-aligned; the count excludes the tag+size.
                8u32.saturating_add(size).saturating_add(size & 1)
            } else {
                u32::MAX // unrecognized: drain to EOF
            };
            if want as usize > CAP {
                want = CAP as u32;
            }
        }
        if hr != S_OK || out.len() >= CAP {
            break;
        }
    }
    kernel32::lock().process_heap.free(&mut ctx.memory, scratch);
    out
}

/// Parse a consumed chunk into a `Doc`: `RIFF DMSG` chunks get their
/// `segh` segment header fields lifted out for `GetLength`/`GetRepeats`;
/// `RIFF DLS ` chunks get their `LIST lins` instruments and `wvpl` wave
/// pool parsed for `IDirectMusicCollection::GetInstrument`.
fn parse_doc(data: &[u8]) -> Doc {
    let mut doc = Doc {
        data: data.to_vec(),
        ..Default::default()
    };
    if data.len() < 12 || &data[0..4] != b"RIFF" {
        return doc;
    }
    match &data[8..12] {
        b"DMSG" => parse_dmsg(&mut doc, data),
        b"DLS " => parse_dls(&mut doc, data),
        b"DMST" => parse_dmst(&mut doc, data),
        _ => {}
    }
    doc
}

/// Decode a NUL-terminated UTF-16 chunk body (`UNAM`, `UNFO` payloads).
fn utf16_str(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
        .trim_end_matches('\0')
        .to_owned()
}

/// A GUID straight out of a loaded document's bytes.
fn guid_bytes(data: &[u8], off: usize) -> GUID {
    let b = data.get(off..off + 16).unwrap_or(&[0; 16]);
    GUID::new(
        u32::from_le_bytes(b[0..4].try_into().unwrap()),
        u16::from_le_bytes(b[4..6].try_into().unwrap()),
        u16::from_le_bytes(b[6..8].try_into().unwrap()),
        b[8..16].try_into().unwrap(),
    )
}

/// `RIFF DMST`: style header (`styh` = timesig + tempo), the `LIST part`
/// bodies, and the `LIST pttn` patterns that schedule them.
fn parse_dmst(doc: &mut Doc, data: &[u8]) {
    let riff_end =
        8usize.saturating_add(u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize);
    for (off, size) in each_chunk(data, 12, riff_end) {
        let body = off + 8;
        match &data[off..off + 4] {
            b"styh" if size >= 12 => {
                doc.tempo = f64::from_le_bytes(data[body + 4..body + 12].try_into().unwrap());
            }
            b"LIST" if &data[body..body + 4] == b"part" => {
                doc.parts
                    .push(parse_part(data, body + 4, body + size as usize));
            }
            b"LIST" if &data[body..body + 4] == b"pttn" => {
                doc.patterns
                    .push(parse_pttn(data, body + 4, body + size as usize));
            }
            _ => {}
        }
    }
}

/// `LIST part`: `prth` (DMUS_IO_STYLEPART, pack(2): 4-byte timesig + 32
/// variation dwords + GUID + measures + flags = 0x9a) then `note` arrays
/// whose first dword is the record size (0x16).
fn parse_part(data: &[u8], start: usize, end: usize) -> StyPart {
    let mut part = StyPart {
        id: GUID::new(0, 0, 0, [0; 8]),
        measures: 0,
        beats: 4,
        grids_per_beat: 2,
        playmode: 0,
        invert_upper: 127,
        invert_lower: 0,
        notes: Vec::new(),
        curves: Vec::new(),
    };
    for (off, size) in each_chunk(data, start, end) {
        let body = off + 8;
        match &data[off..off + 4] {
            b"prth" if size >= 0x9a => {
                part.beats = data[body];
                part.grids_per_beat =
                    u16::from_le_bytes(data[body + 2..body + 4].try_into().unwrap());
                part.id = guid_bytes(data, body + 132);
                part.measures =
                    u16::from_le_bytes(data[body + 148..body + 150].try_into().unwrap());
                part.playmode = data[body + 150];
                part.invert_upper = data[body + 151];
                part.invert_lower = data[body + 152];
            }
            b"note" if size >= 4 => {
                let rec = u32::from_le_bytes(data[body..body + 4].try_into().unwrap()) as usize;
                if rec < 16 {
                    continue;
                }
                let count = (size as usize - 4) / rec;
                part.notes = (0..count.min(4096))
                    .filter_map(|i| {
                        let b = data.get(body + 4 + i * rec..body + 4 + i * rec + rec)?;
                        if rec < 22 {
                            return None;
                        }
                        Some(StyNote {
                            grid_start: i32::from_le_bytes(b[0..4].try_into().unwrap()),
                            variation: u32::from_le_bytes(b[4..8].try_into().unwrap()),
                            duration: i32::from_le_bytes(b[8..12].try_into().unwrap()),
                            time_offset: i16::from_le_bytes(b[12..14].try_into().unwrap()),
                            music_value: u16::from_le_bytes(b[14..16].try_into().unwrap()),
                            velocity: b[16],
                            playmode: b[21],
                        })
                    })
                    .collect();
            }
            b"crve" if size >= 4 => {
                let rec = u32::from_le_bytes(data[body..body + 4].try_into().unwrap()) as usize;
                if rec < 28 {
                    continue;
                }
                let count = (size as usize - 4) / rec;
                part.curves = (0..count.min(4096))
                    .filter_map(|i| {
                        let b = data.get(body + 4 + i * rec..body + 4 + i * rec + rec)?;
                        Some(StyCurve {
                            grid_start: i32::from_le_bytes(b[0..4].try_into().unwrap()),
                            variation: u32::from_le_bytes(b[4..8].try_into().unwrap()),
                            duration: i32::from_le_bytes(b[8..12].try_into().unwrap()),
                            reset_duration: i32::from_le_bytes(b[12..16].try_into().unwrap()),
                            time_offset: i16::from_le_bytes(b[16..18].try_into().unwrap()),
                            start: i16::from_le_bytes(b[18..20].try_into().unwrap()),
                            end: i16::from_le_bytes(b[20..22].try_into().unwrap()),
                            reset: i16::from_le_bytes(b[22..24].try_into().unwrap()),
                            etype: b[24],
                            shape: b[25],
                            cc: b[26],
                            flags: b[27],
                        })
                    })
                    .collect();
            }
            _ => {}
        }
    }
    part
}

/// `LIST pttn`: `ptnh` (10-byte pattern header: 4-byte timesig +
/// groove range + embellishment + measures) then `LIST pref` wrappers
/// around `prfc` part references and an optional `mtfs` motif setting.
fn parse_pttn(data: &[u8], start: usize, end: usize) -> StyPattern {
    let mut pat = StyPattern {
        name: String::new(),
        measures: 0,
        embellishment: 0,
        measure_grids: 8,
        grids_per_beat: 2,
        groove_bottom: 0,
        groove_top: 0,
        motif: false,
        parts: Vec::new(),
    };
    for (off, size) in each_chunk(data, start, end) {
        let body = off + 8;
        match &data[off..off + 4] {
            b"ptnh" if size >= 10 => {
                let beats = data[body] as u32;
                let grids = u16::from_le_bytes(data[body + 2..body + 4].try_into().unwrap());
                pat.grids_per_beat = grids.max(1);
                pat.measure_grids = beats.max(1) * grids.max(1) as u32;
                pat.groove_bottom = data[body + 4];
                pat.groove_top = data[body + 5];
                pat.embellishment =
                    u16::from_le_bytes(data[body + 6..body + 8].try_into().unwrap());
                pat.measures = u16::from_le_bytes(data[body + 8..body + 10].try_into().unwrap());
            }
            b"mtfs" => pat.motif = true,
            b"LIST" if &data[body..body + 4] == b"pref" => {
                for (poff, psize) in each_chunk(data, body + 4, body + size as usize) {
                    let pbody = poff + 8;
                    if &data[poff..poff + 4] == b"prfc" && psize >= 0x16 {
                        let pchannel = if psize >= 0x1c {
                            u32::from_le_bytes(data[pbody + 24..pbody + 28].try_into().unwrap())
                        } else {
                            u16::from_le_bytes(data[pbody + 16..pbody + 18].try_into().unwrap())
                                as u32
                        };
                        pat.parts.push(StyPartRef {
                            part_id: guid_bytes(data, pbody),
                            pchannel,
                            lock: if psize >= 0x13 { data[pbody + 18] } else { 0 },
                            level: if psize >= 0x14 { data[pbody + 19] } else { 0 },
                            variation_mode: if psize >= 0x16 { data[pbody + 21] } else { 0 },
                        });
                    }
                }
            }
            b"LIST" if &data[body..body + 4] == b"UNFO" || &data[body..body + 4] == b"INFO" => {
                for (noff, nsize) in each_chunk(data, body + 4, body + size as usize) {
                    let nbody = noff + 8;
                    if &data[noff..noff + 4] == b"UNAM" {
                        pat.name = utf16_str(&data[nbody..nbody + nsize as usize]);
                    } else if &data[noff..noff + 4] == b"INAM" && pat.name.is_empty() {
                        pat.name = String::from_utf8_lossy(&data[nbody..nbody + nsize as usize])
                            .trim_end_matches('\0')
                            .to_owned();
                    }
                }
            }
            _ => {}
        }
    }
    pat
}

/// The `RIFF DMSG` walk `parse_doc` split out: `segh` fields and the
/// `LIST trkl` track list.
fn parse_dmsg(doc: &mut Doc, data: &[u8]) {
    let riff_size = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    let end = data.len().min(8usize.saturating_add(riff_size));
    let mut off = 12usize;
    // segh is DMUS_IO_SEGMENT_HEADER: dwRepeats, mtLength, mtPlayStart,
    // mtLoopStart, mtLoopEnd, dwResolution — 24 bytes.
    while off + 8 <= end {
        let size = u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap()) as usize;
        let body = off + 8;
        if &data[off..off + 4] == b"segh" && size >= 24 && body + 24 <= data.len() {
            doc.repeats = u32::from_le_bytes(data[body..body + 4].try_into().unwrap());
            doc.length = u32::from_le_bytes(data[body + 4..body + 8].try_into().unwrap());
            doc.play_start = u32::from_le_bytes(data[body + 8..body + 12].try_into().unwrap());
            doc.loop_start = u32::from_le_bytes(data[body + 12..body + 16].try_into().unwrap());
            doc.loop_end = u32::from_le_bytes(data[body + 16..body + 20].try_into().unwrap());
        }
        if &data[off..off + 4] == b"LIST" && &data[body..body + 4] == b"trkl" {
            parse_track_list(doc, data, body + 4, body + size);
        }
        off = body.saturating_add(size).saturating_add(size & 1);
    }
}

/// Iterate the `[start, end)` chunk headers inside `data`.
fn each_chunk(data: &[u8], start: usize, end: usize) -> impl Iterator<Item = (usize, u32)> + '_ {
    let end = end.min(data.len());
    let mut off = start;
    std::iter::from_fn(move || {
        while off + 8 <= end {
            let size = u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap());
            let at = off;
            off = off
                .saturating_add(8)
                .saturating_add(size as usize)
                .saturating_add(size as usize & 1);
            if at + 8 + size as usize <= data.len() {
                return Some((at, size));
            }
        }
        None
    })
}

/// `RIFF DLS `: collect the `LIST lins` instruments, the `ptbl` pool cues,
/// and the `LIST wvpl` waves the instruments point at.
fn parse_dls(doc: &mut Doc, data: &[u8]) {
    let riff_end =
        8usize.saturating_add(u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize);
    let mut cues: Vec<u32> = Vec::new();
    let mut wvpl_body = 0usize;
    for (off, size) in each_chunk(data, 12, riff_end) {
        let body = off + 8;
        match &data[off..off + 4] {
            b"LIST" if &data[body..body + 4] == b"lins" => {
                parse_lins(&mut doc.instruments, data, body + 4, body + size as usize);
            }
            b"LIST" if &data[body..body + 4] == b"wvpl" => {
                wvpl_body = body + 4;
            }
            b"ptbl" if size >= 8 => {
                let count = u32::from_le_bytes(data[body + 4..body + 8].try_into().unwrap());
                cues = (0..count.min(4096))
                    .filter_map(|i| {
                        data.get(body + 8 + i as usize * 4..body + 12 + i as usize * 4)
                            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                    })
                    .collect();
            }
            _ => {}
        }
    }
    // Cues are offsets into the `wvpl` data (past its `wvpl` tag); the wave
    // at that spot supplies the format and the PCM payload's byte range.
    for (index, &cue) in cues.iter().enumerate() {
        let Some(wstart) = wvpl_body.checked_add(cue as usize) else {
            continue;
        };
        if wstart + 12 > data.len()
            || &data[wstart..wstart + 4] != b"LIST"
            || &data[wstart + 8..wstart + 12] != b"wave"
        {
            continue;
        }
        let wend = wstart
            + 8
            + u32::from_le_bytes(data[wstart + 4..wstart + 8].try_into().unwrap()) as usize;
        let mut wave = DlsWave {
            table_index: index as u32,
            channels: 0,
            rate: 0,
            bits: 0,
            wave_loop: None,
            atten: 0,
            data_off: 0,
            data_len: 0,
        };
        for (off, size) in each_chunk(data, wstart + 12, wend) {
            let body = off + 8;
            match &data[off..off + 4] {
                b"fmt " if size >= 16 => {
                    wave.channels =
                        u16::from_le_bytes(data[body + 2..body + 4].try_into().unwrap());
                    wave.rate = u32::from_le_bytes(data[body + 4..body + 8].try_into().unwrap());
                    wave.bits = u16::from_le_bytes(data[body + 14..body + 16].try_into().unwrap());
                }
                b"wsmp" if size >= 0x24 => {
                    wave.atten = i32::from_le_bytes(data[body + 8..body + 12].try_into().unwrap());
                    // WSMPL (20 bytes) then LOOP: cbSize, ulLoopType,
                    // ulLoopStart, ulLoopLength.
                    let loop_start =
                        u32::from_le_bytes(data[body + 28..body + 32].try_into().unwrap());
                    let loop_len =
                        u32::from_le_bytes(data[body + 32..body + 36].try_into().unwrap());
                    wave.wave_loop = Some((loop_start, loop_len));
                }
                b"data" => {
                    wave.data_off = body;
                    wave.data_len = size as usize;
                }
                _ => {}
            }
        }
        if wave.data_len != 0 {
            doc.waves.push(wave);
        }
    }
}

/// `LIST lins` → each `LIST ins ` child parses into a `DlsInstrument`.
fn parse_lins(out: &mut Vec<DlsInstrument>, data: &[u8], start: usize, end: usize) {
    for (off, size) in each_chunk(data, start, end) {
        let body = off + 8;
        if &data[off..off + 4] == b"LIST" && &data[body..body + 4] == b"ins " {
            out.push(parse_ins(data, body + 4, body + size as usize));
        }
    }
}

/// One `LIST ins ` body: `insh` carries `{cRegions, ulBank, ulInstrument}`,
/// `LIST lrgn` the regions, and `INFO`/`INAM` the display name.
fn parse_ins(data: &[u8], start: usize, end: usize) -> DlsInstrument {
    let mut inst = DlsInstrument {
        bank: 0,
        program: 0,
        regions: Vec::new(),
        art: Vec::new(),
        name: String::new(),
    };
    for (off, size) in each_chunk(data, start, end) {
        let body = off + 8;
        match &data[off..off + 4] {
            b"insh" if size >= 12 => {
                inst.bank = u32::from_le_bytes(data[body + 4..body + 8].try_into().unwrap());
                inst.program = u32::from_le_bytes(data[body + 8..body + 12].try_into().unwrap());
            }
            b"LIST" if &data[body..body + 4] == b"lrgn" => {
                for (roff, rsize) in each_chunk(data, body + 4, body + size as usize) {
                    let rbody = roff + 8;
                    if &data[roff..roff + 4] == b"LIST" && &data[rbody..rbody + 4] == b"rgn " {
                        inst.regions
                            .push(parse_rgn(data, rbody + 4, rbody + rsize as usize));
                    }
                }
            }
            b"LIST" if &data[body..body + 4] == b"lart" || &data[body..body + 4] == b"lar1" => {
                parse_art(data, body + 4, body + size as usize, &mut inst.art);
            }
            b"LIST" if &data[body..body + 4] == b"INFO" => {
                for (noff, nsize) in each_chunk(data, body + 4, body + size as usize) {
                    if &data[noff..noff + 4] == b"INAM" {
                        let nbody = noff + 8;
                        inst.name = String::from_utf8_lossy(
                            &data[nbody..(nbody + nsize as usize).min(data.len())],
                        )
                        .trim_end_matches('\0')
                        .to_string();
                    }
                }
            }
            _ => {}
        }
    }
    inst
}

/// One `LIST rgn ` body: `rgnh` key/velocity ranges, `wsmp` tuning, and
/// `wlnk`'s pool index.
fn parse_rgn(data: &[u8], start: usize, end: usize) -> DlsRegion {
    let mut rgn = DlsRegion {
        key_lo: 0,
        key_hi: 0x7f,
        vel_lo: 0,
        vel_hi: 0x7f,
        options: 0,
        key_group: 0,
        unity_note: 60,
        fine_tune: 0,
        attenuation: 0,
        wave_loop: None,
        wave_index: 0,
        art: Vec::new(),
    };
    for (off, size) in each_chunk(data, start, end) {
        let body = off + 8;
        match &data[off..off + 4] {
            b"rgnh" if size >= 12 => {
                rgn.key_lo = u16::from_le_bytes(data[body..body + 2].try_into().unwrap());
                rgn.key_hi = u16::from_le_bytes(data[body + 2..body + 4].try_into().unwrap());
                rgn.vel_lo = u16::from_le_bytes(data[body + 4..body + 6].try_into().unwrap());
                rgn.vel_hi = u16::from_le_bytes(data[body + 6..body + 8].try_into().unwrap());
                rgn.options = u16::from_le_bytes(data[body + 8..body + 10].try_into().unwrap());
                rgn.key_group = u16::from_le_bytes(data[body + 10..body + 12].try_into().unwrap());
            }
            b"wsmp" if size >= 20 => {
                rgn.unity_note = u16::from_le_bytes(data[body + 4..body + 6].try_into().unwrap());
                rgn.fine_tune = i16::from_le_bytes(data[body + 6..body + 8].try_into().unwrap());
                rgn.attenuation = i32::from_le_bytes(data[body + 8..body + 12].try_into().unwrap());
                if size >= 0x24 {
                    let loop_start =
                        u32::from_le_bytes(data[body + 20..body + 24].try_into().unwrap());
                    let loop_len =
                        u32::from_le_bytes(data[body + 32..body + 36].try_into().unwrap());
                    rgn.wave_loop = Some((loop_start, loop_len));
                }
            }
            b"wlnk" if size >= 12 => {
                rgn.wave_index = u32::from_le_bytes(data[body + 8..body + 12].try_into().unwrap());
            }
            b"LIST" if &data[body..body + 4] == b"lart" || &data[body..body + 4] == b"lar1" => {
                parse_art(data, body + 4, body + size as usize, &mut rgn.art);
            }
            _ => {}
        }
    }
    rgn
}

/// `LIST lart`/`lar1` children are `art1` chunks — a CONNECTIONLIST
/// `{cbSize, cConnections}` header followed by 12-byte CONNECTION records
/// `{usSource, usControl, usDestination, usTransform, lScale}`.
fn parse_art(data: &[u8], start: usize, end: usize, out: &mut Vec<DlsConn>) {
    for (off, size) in each_chunk(data, start, end) {
        let body = off + 8;
        if &data[off..off + 4] != b"art1" || size < 8 {
            continue;
        }
        let cend = (body + size as usize).min(data.len()).min(end);
        let n = u32::from_le_bytes(data[body + 4..body + 8].try_into().unwrap()) as usize;
        for i in 0..n.min(512) {
            let r = body + 8 + i * 12;
            if r + 12 > cend {
                break;
            }
            out.push(DlsConn {
                src: u16::from_le_bytes(data[r..r + 2].try_into().unwrap()),
                ctl: u16::from_le_bytes(data[r + 2..r + 4].try_into().unwrap()),
                dst: u16::from_le_bytes(data[r + 4..r + 6].try_into().unwrap()),
                scale: i32::from_le_bytes(data[r + 8..r + 12].try_into().unwrap()),
            });
        }
    }
}

/// Walk a `LIST trkl` body: each `RIFF DMTK` child is a track whose `trkh`
/// chunk carries the class GUID and group/position fields.
fn parse_track_list(doc: &mut Doc, data: &[u8], mut off: usize, end: usize) {
    let end = end.min(data.len());
    while off + 12 <= end {
        let size = u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap()) as usize;
        let body = off + 8;
        if &data[off..off + 4] == b"RIFF" && &data[body..body + 4] == b"DMTK" {
            // trkh = DMUS_IO_TRACK_HEADER: guidClassID, dwPosition,
            // dwGroupBits, ckid, ccbType — 32 bytes.
            let mut inner = body + 4;
            let track_end = (body + size - 4).min(data.len());
            while inner + 8 <= track_end {
                let isz =
                    u32::from_le_bytes(data[inner + 4..inner + 8].try_into().unwrap()) as usize;
                let ibody = inner + 8;
                if &data[inner..inner + 4] == b"tetr" && isz >= 20 {
                    // Tempo track: u32 cbSize + items {lTime i32, pad u32,
                    // dblTempo f64}. Every item lands in `tempos`; the
                    // first also sets the segment tempo.
                    let cb = u32::from_le_bytes(data[ibody..ibody + 4].try_into().unwrap());
                    if cb >= 16 {
                        let n = (isz - 4) / cb as usize;
                        for i in 0..n.min(256) {
                            let r = ibody + 4 + i * cb as usize;
                            if r + 16 > data.len() {
                                break;
                            }
                            let time = i32::from_le_bytes(data[r..r + 4].try_into().unwrap());
                            let t = f64::from_le_bytes(data[r + 8..r + 16].try_into().unwrap());
                            if t > 0.0 {
                                doc.tempos.push((time, t));
                            }
                        }
                        doc.tempos.sort_by_key(|t| t.0);
                        if let Some((_, t)) = doc.tempos.first() {
                            doc.tempo = *t;
                        }
                    }
                }
                if &data[inner..inner + 4] == b"cmnd" && isz >= 4 {
                    // Command track: u32 record size + DMUS_IO_COMMAND
                    // records {mtTime i32, wMeasure, bBeat, bCommand,
                    // bGrooveLevel, bGrooveRange, ...} — keep the groove
                    // commands (bCommand 0).
                    let rec =
                        u32::from_le_bytes(data[ibody..ibody + 4].try_into().unwrap()) as usize;
                    if rec >= 11 {
                        let n = (isz - 4) / rec;
                        for i in 0..n.min(1024) {
                            let r = &data[ibody + 4 + i * rec..];
                            if r[7] == 0 {
                                doc.commands.push(SegCmd {
                                    time: i32::from_le_bytes(r[0..4].try_into().unwrap()),
                                    groove: r[8],
                                    range: r[9],
                                });
                            }
                        }
                        doc.commands.sort_by_key(|c| c.time);
                    }
                }
                if &data[inner..inner + 4] == b"seqt" && isz >= 4 {
                    // Sequence track: holds `evtl` (DMUS_IO_SEQ_ITEM
                    // array) and `curl` chunks. Keep note-on items only.
                    for (soff, ssize) in each_chunk(data, ibody, ibody + isz) {
                        let sbody = soff + 8;
                        if &data[soff..soff + 4] != b"evtl" || ssize < 4 {
                            continue;
                        }
                        let rec =
                            u32::from_le_bytes(data[sbody..sbody + 4].try_into().unwrap()) as usize;
                        if rec < 17 {
                            continue;
                        }
                        let n = (ssize as usize - 4) / rec;
                        for i in 0..n.min(8192) {
                            let r = &data[sbody + 4 + i * rec..];
                            // bStatus high nibble 0x9 = note on; velocity
                            // 0 means off.
                            if r[14] & 0xf0 == 0x90 && r[16] > 0 {
                                doc.seq.push(SegEvent {
                                    tick: i32::from_le_bytes(r[0..4].try_into().unwrap()),
                                    dur: i32::from_le_bytes(r[4..8].try_into().unwrap()),
                                    pchannel: u32::from_le_bytes(r[8..12].try_into().unwrap()),
                                    pitch: r[15],
                                    vel: r[16],
                                });
                            }
                        }
                    }
                    doc.seq.sort_by_key(|e| e.tick);
                }
                if &data[inner..inner + 4] == b"trkh" && isz >= 32 && ibody + 32 <= data.len() {
                    let clsid = GUID::read_from_bytes(&data[ibody..ibody + 16]).unwrap();
                    let position =
                        u32::from_le_bytes(data[ibody + 16..ibody + 20].try_into().unwrap());
                    let group =
                        u32::from_le_bytes(data[ibody + 20..ibody + 24].try_into().unwrap());
                    parse_chord_track(doc, data, body + 4, track_end);
                    let style_file = style_track_file(data, ibody + isz, track_end);
                    doc.tracks.push(DocTrack {
                        clsid,
                        group,
                        position,
                        data_off: off,
                        data_len: size + 8,
                        style_file,
                    });
                }
                inner = ibody.saturating_add(isz).saturating_add(isz & 1);
            }
        }
        off = body.saturating_add(size).saturating_add(size & 1);
    }
}

/// A chord track's `LIST cord` inside a `DMTK`: `crdh` (the track scale)
/// then `crdb` records — a `DMUS_IO_CHORD` header (40 bytes: UTF-16 name,
/// `mtTime`, measure/beat) followed by a counted `DMUS_IO_SUBCHORD` array.
fn parse_chord_track(doc: &mut Doc, data: &[u8], start: usize, end: usize) {
    for (off, size) in each_chunk(data, start, end) {
        let body = off + 8;
        if &data[off..off + 4] != b"LIST" || &data[body..body + 4] != b"cord" {
            continue;
        }
        for (coff, csize) in each_chunk(data, body + 4, body + size as usize) {
            if &data[coff..coff + 4] != b"crdb" {
                continue;
            }
            let cb = coff + 8;
            let ce = (cb + csize as usize).min(data.len());
            if cb + 8 > ce {
                continue;
            }
            let cb_chord = u32::from_le_bytes(data[cb..cb + 4].try_into().unwrap()) as usize;
            if cb_chord < 40 || cb + 4 + cb_chord + 8 > ce {
                continue;
            }
            let name = utf16_str(&data[cb + 4..cb + 36]);
            let time = i32::from_le_bytes(data[cb + 36..cb + 40].try_into().unwrap());
            let mut p = cb + 4 + cb_chord;
            let nsub = u32::from_le_bytes(data[p..p + 4].try_into().unwrap()) as usize;
            let cbs = u32::from_le_bytes(data[p + 4..p + 8].try_into().unwrap()) as usize;
            p += 8;
            let mut subs = Vec::new();
            for _ in 0..nsub.min(8) {
                if cbs < 20 || p + cbs > ce {
                    break;
                }
                let s = &data[p..p + cbs];
                subs.push(SegSubChord {
                    chord_pat: u32::from_le_bytes(s[0..4].try_into().unwrap()),
                    scale_pat: u32::from_le_bytes(s[4..8].try_into().unwrap()),
                    inversion_pts: u32::from_le_bytes(s[8..12].try_into().unwrap()),
                    levels: u32::from_le_bytes(s[12..16].try_into().unwrap()),
                    chord_root: s[16],
                    scale_root: s[17],
                });
                p += cbs;
            }
            doc.chords.push(SegChord { time, name, subs });
        }
    }
    doc.chords.sort_by_key(|c| c.time);
}

/// A style track's `.sty` file: inside the `DMTK`, the `LIST sttr` holds
/// `LIST strf` entries (`stmp` index + a `DMRF` file ref).
fn style_track_file(data: &[u8], start: usize, end: usize) -> Option<String> {
    let mut out = None;
    for (off, size) in each_chunk(data, start, end) {
        let body = off + 8;
        if &data[off..off + 4] != b"LIST" || &data[body..body + 4] != b"sttr" {
            continue;
        }
        for (soff, ssize) in each_chunk(data, body + 4, body + size as usize) {
            let sbody = soff + 8;
            if &data[soff..soff + 4] != b"LIST" || &data[sbody..sbody + 4] != b"strf" {
                continue;
            }
            for (doff, dsize) in each_chunk(data, sbody + 4, sbody + ssize as usize) {
                let dbody = doff + 8;
                if &data[doff..doff + 4] == b"LIST" && &data[dbody..dbody + 4] == b"DMRF" {
                    let name = band::dmrf_file_name(data, dbody + 4, dbody + dsize as usize);
                    if !name.is_empty() {
                        out = Some(name);
                    }
                }
            }
        }
    }
    out
}

/// Shared QueryInterface for the stub objects (this, riid, ppv).
macro_rules! query_interface {
    ($name:ident, $iids:expr) => {
        #[allow(non_snake_case)]
        pub fn $name(ctx: &mut Context) -> runtime::Cont {
            let esp = ctx.cpu.regs.esp;
            let return_addr = ctx.memory.read::<u32>(esp);
            let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
            let riid = ctx.memory.read::<u32>(esp.wrapping_add(8));
            let ppv = crate::Ptr::<u32>::new(ctx.memory.read::<u32>(esp.wrapping_add(12)));
            let mut ret = S_OK;
            if ppv.addr == 0 {
                ret = E_POINTER;
            } else {
                match read_guid(ctx, riid) {
                    Some(iid) if iid_matches(&iid, $iids) => {
                        if ppv.write(&mut ctx.memory, this).is_none() {
                            ret = E_POINTER;
                        } else {
                            // QueryInterface AddRefs the returned pointer.
                            add_ref_object(this);
                        }
                    }
                    Some(_) => {
                        if ppv.write(&mut ctx.memory, 0).is_none() {
                            ret = E_POINTER;
                        } else {
                            ret = E_NOINTERFACE;
                        }
                    }
                    None => {
                        let _ = ppv.write(&mut ctx.memory, 0);
                        ret = E_POINTER;
                    }
                }
            }
            ctx.cpu.regs.eax = ret;
            ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
            ctx.indirect(return_addr)
        }
    };
}

/// The most recently created port: `directmusic::CreatePort` sets it and
/// performances fall back to it when the game does not `AddPort`.
static LAST_PORT: Mutex<u32> = Mutex::new(0);

/// perf address -> port address, recorded by `AddPort`.
static PERF_PORTS: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

/// The port a performance forwards downloads to.
fn perf_port(perf: u32) -> u32 {
    PERF_PORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&perf)
        .copied()
        .unwrap_or_else(|| *LAST_PORT.lock().unwrap_or_else(|e| e.into_inner()))
}

/// A band `DMRF` file reference resolved to a collection object's document
/// key (the object doubles as the key; refs never drop, like a real
/// loader's object cache).
fn collection_doc(ctx: &mut Context, name: &str) -> Option<u32> {
    static CACHE: Mutex<BTreeMap<String, u32>> = Mutex::new(BTreeMap::new());
    let key = name.to_ascii_lowercase();
    {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&doc) = cache.get(&key) {
            return Some(doc);
        }
    }
    let data = loader::resolve_content_file(name)?;
    let vtable = collection::get_vtable(ctx);
    let obj = new_doc_object(ctx, vtable, 0)?;
    docs().insert(obj, parse_doc(&data));
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, obj);
    Some(obj)
}

pub mod performance {
    use super::*;

    query_interface!(
        QueryInterface_stub,
        &[IID_IDirectMusicPerformance, IID_IDirectMusicPerformance2]
    );

    /// Init(this, ppDirectMusic, pDirectSound, hWnd): hands back an
    /// IDirectMusic stub so the game's port setup has something to call.
    #[allow(non_snake_case)]
    pub fn Init_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let pp_direct_music = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let mut ret = S_OK;
        if pp_direct_music != 0 {
            let vtable = super::directmusic::get_vtable(ctx);
            match new_object(ctx, vtable) {
                Some(dmusic) => {
                    if crate::Ptr::<u32>::new(pp_direct_music)
                        .write(&mut ctx.memory, dmusic)
                        .is_none()
                    {
                        ret = E_POINTER;
                    }
                }
                None => ret = E_OUTOFMEMORY,
            }
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(5 * 4);
        ctx.indirect(return_addr)
    }

    /// PlaySegment(this, pSegment, dwFlags, i64StartTime, ppSegmentState).
    #[allow(non_snake_case)]
    pub fn PlaySegment_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let segment = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let flags = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let pp_segment_state = ctx.memory.read::<u32>(esp.wrapping_add(24));
        let mut ret = S_OK;
        if pp_segment_state != 0 {
            if !crate::ddraw::guest_range(ctx, pp_segment_state, 4) {
                ret = E_POINTER;
            } else {
                // Hand back a segment-state object sharing the segment's doc;
                // the game holds it for IsPlaying/Stop.
                let doc = if segment != 0 {
                    doc_of(ctx, segment)
                } else {
                    0
                };
                ret = super::segstate::create(ctx, pp_segment_state, doc);
            }
        }
        if ret == S_OK && segment != 0 {
            super::start_playing(ctx, this, segment, flags);
        }
        log::debug!(
            "dmusic PlaySegment seg={segment:#x} flags={flags:#x} (ret={return_addr:#x}) = {ret:#x}"
        );
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(7 * 4);
        ctx.indirect(return_addr)
    }

    /// Stop(this, pSegment, pSegmentState, mtTime, dwFlags): drop the matching
    /// playing entry (all of them when both object args are null).
    #[allow(non_snake_case)]
    pub fn Stop_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let seg = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let state = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let mut playing = PLAYING.lock().unwrap_or_else(|e| e.into_inner());
        if seg == 0 && state == 0 {
            playing.clear();
        } else {
            let keys = [seg, state]
                .into_iter()
                .filter(|&o| o != 0)
                .map(|o| doc_of(ctx, o))
                .collect::<Vec<_>>();
            playing.retain(|p| !keys.contains(&p.seg));
        }
        log::debug!(
            "dmusic Stop seg={seg:#x} state={state:#x} live={} (ret={return_addr:#x})",
            playing.len()
        );
        ctx.cpu.regs.eax = S_OK;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(6 * 4);
        ctx.indirect(return_addr)
    }

    stub_out!(GetSegmentState_stub, 3, 1);
    stub!(SetPrepareTime_stub, 2);
    stub_out!(GetPrepareTime_stub, 2, 1);
    stub!(SetBumperLength_stub, 2);
    stub_out!(GetBumperLength_stub, 2, 1);
    stub!(SendPMsg_stub, 2);
    stub_out!(MusicToReferenceTime_stub, 3, 2, S_OK, u64);
    stub_out!(ReferenceToMusicTime_stub, 4, 3);

    /// IsPlaying(this, pSegment, pSegmentState): `S_OK` while the segment's
    /// synth state is live, `S_FALSE` once it stops. (The game treats this
    /// as an HRESULT, not a BOOL.)
    #[allow(non_snake_case)]
    pub fn IsPlaying_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let seg = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let state = ctx.memory.read::<u32>(esp.wrapping_add(12));
        // Either object resolves to the playing segment's doc — a segment
        // state shares its segment's document.
        let obj = if seg != 0 { seg } else { state };
        let key = if obj != 0 { doc_of(ctx, obj) } else { 0 };
        let live = PLAYING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|p| p.seg == key || obj == 0);
        ctx.cpu.regs.eax = if live { S_OK } else { S_FALSE };
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    /// GetTime(this, prtNow, pmtNow): zero both out params.
    #[allow(non_snake_case)]
    pub fn GetTime_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let prt_now = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let pmt_now = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let mut ret = S_OK;
        if prt_now != 0
            && crate::Ptr::<u64>::new(prt_now)
                .write(&mut ctx.memory, 0)
                .is_none()
        {
            ret = E_POINTER;
        }
        if pmt_now != 0
            && crate::Ptr::<u32>::new(pmt_now)
                .write(&mut ctx.memory, 0)
                .is_none()
        {
            ret = E_POINTER;
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    stub_out!(AllocPMsg_stub, 3, 2);
    stub!(FreePMsg_stub, 2);
    stub_out!(GetGraph_stub, 2, 1);
    stub!(SetGraph_stub, 2);
    stub!(SetNotificationHandle_stub, 4);
    stub_out!(GetNotificationPMsg_stub, 2, 1);
    stub!(AddNotificationType_stub, 2);
    stub!(RemoveNotificationType_stub, 2);

    /// AddPort(this, pPort): record the performance's port so the
    /// download path knows where instruments go.
    #[allow(non_snake_case)]
    pub fn AddPort_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let port = ctx.memory.read::<u32>(esp.wrapping_add(8));
        if port != 0 {
            PERF_PORTS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(this, port);
        }
        log::debug!("dmusic perf AddPort this={this:#x} port={port:#x} (ret={return_addr:#x})");
        ctx.cpu.regs.eax = S_OK;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    /// RemovePort(this, pPort): drop the recorded mapping.
    #[allow(non_snake_case)]
    pub fn RemovePort_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        PERF_PORTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&this);
        ctx.cpu.regs.eax = S_OK;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    stub!(AssignPChannelBlock_stub, 4);
    stub!(AssignPChannel_stub, 5);

    /// PChannelInfo(this, dwPChannel, ppPort, pdwGroup, pdwMChannel): report
    /// the performance's port and mirror the pchannel as the MIDI channel.
    #[allow(non_snake_case)]
    pub fn PChannelInfo_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let pchannel = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let port = perf_port(this);
        let outs = [
            ctx.memory.read::<u32>(esp.wrapping_add(12)),
            ctx.memory.read::<u32>(esp.wrapping_add(16)),
            ctx.memory.read::<u32>(esp.wrapping_add(20)),
        ];
        let vals = [port, 0, pchannel];
        let mut ret = S_OK;
        for (out, val) in outs.into_iter().zip(vals) {
            if out != 0
                && crate::Ptr::<u32>::new(out)
                    .write(&mut ctx.memory, val)
                    .is_none()
            {
                ret = E_POINTER;
            }
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(6 * 4);
        ctx.indirect(return_addr)
    }

    /// DownloadInstrument(this, pInstrument, dwPChannel,
    /// ppDownloadedInstrument, pNoteRanges, dwNumNoteRanges, ppPort,
    /// pdwGroup, pdwMChannel): forward to the performance's port like the
    /// real performance does; the out params report where it went.
    #[allow(non_snake_case)]
    pub fn DownloadInstrument_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let p_inst = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let pchannel = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let pp_downloaded = ctx.memory.read::<u32>(esp.wrapping_add(16));
        let pp_port = ctx.memory.read::<u32>(esp.wrapping_add(28));
        let p_group = ctx.memory.read::<u32>(esp.wrapping_add(32));
        let p_mchannel = ctx.memory.read::<u32>(esp.wrapping_add(36));
        let port = perf_port(this);
        let mut ret = port_download_instrument(ctx, port, p_inst, pchannel, pp_downloaded);
        for (out, val) in [(pp_port, port), (p_group, 0), (p_mchannel, pchannel)] {
            if out != 0
                && crate::Ptr::<u32>::new(out)
                    .write(&mut ctx.memory, val)
                    .is_none()
            {
                ret = E_POINTER;
            }
        }
        log::debug!(
            "dmusic perf DownloadInstrument inst={p_inst:#x} pchannel={pchannel:#x} port={port:#x} (ret={return_addr:#x}) = {ret:#x}"
        );
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(10 * 4);
        ctx.indirect(return_addr)
    }
    stub!(Invalidate_stub, 3);
    stub!(GetParam_stub, 7);
    stub!(SetParam_stub, 6);
    stub!(GetGlobalParam_stub, 4);
    stub!(SetGlobalParam_stub, 4);
    stub_out!(GetLatencyTime_stub, 2, 1, S_OK, u64);
    stub_out!(GetQueueTime_stub, 2, 1, S_OK, u64);
    stub!(AdjustTime_stub, 3);

    /// CloseDown(this): stops every playing segment and frees the
    /// performance's ports — the game calls it when the DMusic session
    /// ends (menu teardown, shutdown).
    #[allow(non_snake_case)]
    pub fn CloseDown_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let live = PLAYING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .count();
        log::debug!("dmusic CloseDown stopped={live} (ret={return_addr:#x})");
        ctx.cpu.regs.eax = S_OK;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(2 * 4);
        ctx.indirect(return_addr)
    }
    stub_out!(GetResolvedTime_stub, 5, 3, S_OK, u64);
    stub!(MIDIToMusic_stub, 6);
    stub!(MusicToMIDI_stub, 6);
    stub!(TimeToRhythm_stub, 7);
    stub!(RhythmToTime_stub, 7);

    // IDirectMusicPerformance2 additions.
    stub!(InitAudio_stub, 8);

    /// PlaySegmentEx(this, pSource, pwzName, pTransition, dwFlags,
    /// i64StartTime, ppSegmentState, pFrom, pAudioPath): same as PlaySegment
    /// when `pSource` is a segment; the music-object+name shape isn't
    /// supported yet.
    #[allow(non_snake_case)]
    pub fn PlaySegmentEx_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let source = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let name_addr = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let flags = ctx.memory.read::<u32>(esp.wrapping_add(20));
        let pp_segment_state = ctx.memory.read::<u32>(esp.wrapping_add(32));
        let mut ret = S_OK;
        if pp_segment_state != 0 {
            if !crate::ddraw::guest_range(ctx, pp_segment_state, 4) {
                ret = E_POINTER;
            } else {
                let doc = if source != 0 { doc_of(ctx, source) } else { 0 };
                ret = super::segstate::create(ctx, pp_segment_state, doc);
            }
        }
        if ret == S_OK && source != 0 {
            super::start_playing(ctx, this, source, flags);
        }
        log::debug!(
            "dmusic PlaySegmentEx source={source:#x} name={name_addr:#x} flags={flags:#x} (ret={return_addr:#x}) = {ret:#x}"
        );
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(11 * 4);
        ctx.indirect(return_addr)
    }
    /// StopEx(this, pSource, pSegmentState, mtTime, dwFlags): same shape as
    /// `Stop`.
    #[allow(non_snake_case)]
    pub fn StopEx_stub(ctx: &mut Context) -> runtime::Cont {
        Stop_stub(ctx)
    }
    stub_out!(ClonePMsg_stub, 3, 2);
    stub_out!(CreateAudioPath_stub, 4, 3);
    stub_out!(CreateStandardAudioPath_stub, 5, 4);
    stub!(SetDefaultAudioPath_stub, 2);
    stub_out!(GetDefaultAudioPath_stub, 2, 1);
    stub!(GetParamEx_stub, 8);

    vtable!(
        PERF_VTABLE,
        get_vtable,
        0xfafc_0000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            Init_stub,
            PlaySegment_stub,
            Stop_stub,
            GetSegmentState_stub,
            SetPrepareTime_stub,
            GetPrepareTime_stub,
            SetBumperLength_stub,
            GetBumperLength_stub,
            SendPMsg_stub,
            MusicToReferenceTime_stub,
            ReferenceToMusicTime_stub,
            IsPlaying_stub,
            GetTime_stub,
            AllocPMsg_stub,
            FreePMsg_stub,
            GetGraph_stub,
            SetGraph_stub,
            SetNotificationHandle_stub,
            GetNotificationPMsg_stub,
            AddNotificationType_stub,
            RemoveNotificationType_stub,
            AddPort_stub,
            RemovePort_stub,
            AssignPChannelBlock_stub,
            AssignPChannel_stub,
            PChannelInfo_stub,
            DownloadInstrument_stub,
            Invalidate_stub,
            GetParam_stub,
            SetParam_stub,
            GetGlobalParam_stub,
            SetGlobalParam_stub,
            GetLatencyTime_stub,
            GetQueueTime_stub,
            AdjustTime_stub,
            CloseDown_stub,
            GetResolvedTime_stub,
            MIDIToMusic_stub,
            MusicToMIDI_stub,
            TimeToRhythm_stub,
            RhythmToTime_stub,
            InitAudio_stub,
            PlaySegmentEx_stub,
            StopEx_stub,
            ClonePMsg_stub,
            CreateAudioPath_stub,
            CreateStandardAudioPath_stub,
            SetDefaultAudioPath_stub,
            GetDefaultAudioPath_stub,
            GetParamEx_stub,
        ]
    );

    pub fn create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
        super::create(
            ctx,
            riid,
            ppv,
            &[IID_IDirectMusicPerformance, IID_IDirectMusicPerformance2],
            get_vtable,
        )
    }
}

pub mod directmusic {
    use super::*;

    query_interface!(QueryInterface_stub, &[IID_IDirectMusic]);
    /// EnumPort(this, dwIndex, pPortCaps): report the one emulated
    /// software-synth port at index 0 and S_FALSE past the end of the
    /// list, which is how callers know enumeration is done.
    #[allow(non_snake_case)]
    pub fn EnumPort_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let index = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let caps = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let ret = if index == 0 {
            write_port_caps(ctx, caps)
        } else if caps == 0 {
            E_POINTER
        } else {
            S_FALSE
        };
        log::debug!("dmusic EnumPort(index={index}) = {ret:#x} (ret={return_addr:#x})");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    stub_out!(CreateMusicBuffer_stub, 4, 2, E_FAIL);

    /// CreatePort(this, rclsidPort, pPortParams, ppPort, pUnkOuter).
    #[allow(non_snake_case)]
    pub fn CreatePort_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let pp_port = ctx.memory.read::<u32>(esp.wrapping_add(16));
        let mut ret = S_OK;
        if pp_port == 0 {
            ret = E_POINTER;
        } else {
            let vtable = super::port::get_vtable(ctx);
            match new_object(ctx, vtable) {
                Some(port) => {
                    *LAST_PORT.lock().unwrap_or_else(|e| e.into_inner()) = port;
                    if crate::Ptr::<u32>::new(pp_port)
                        .write(&mut ctx.memory, port)
                        .is_none()
                    {
                        ret = E_POINTER;
                    }
                }
                None => ret = E_OUTOFMEMORY,
            }
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(6 * 4);
        ctx.indirect(return_addr)
    }

    stub_out!(EnumMasterClock_stub, 3, 2, E_FAIL);
    stub_out!(GetMasterClock_stub, 3, 2, E_FAIL);
    stub!(SetMasterClock_stub, 2);
    stub!(Activate_stub, 2);

    /// GetDefaultPort(this, pguidDefaultPort): report the emulated
    /// software-synth port's GUID.
    #[allow(non_snake_case)]
    pub fn GetDefaultPort_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let out = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let ret = if out == 0 {
            E_POINTER
        } else {
            match crate::Ptr::<GUID>::new(out).write(&mut ctx.memory, GUID_PortSynth) {
                Some(()) => S_OK,
                None => E_POINTER,
            }
        };
        log::debug!("dmusic GetDefaultPort = {ret:#x} (ret={return_addr:#x})");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }
    stub!(SetDirectSound_stub, 3);
    stub!(SetExternalMasterClock_stub, 2);

    vtable!(
        MUSIC_VTABLE,
        get_vtable,
        0xfafc_1000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            EnumPort_stub,
            CreateMusicBuffer_stub,
            CreatePort_stub,
            EnumMasterClock_stub,
            GetMasterClock_stub,
            SetMasterClock_stub,
            Activate_stub,
            GetDefaultPort_stub,
            SetDirectSound_stub,
            SetExternalMasterClock_stub,
        ]
    );
}

/// What the emulated port holds after a download: which instruments it has
/// and which pchannel maps to which patch.
#[derive(Default)]
struct PortState {
    /// `(patch, collection doc)` pairs downloaded to the port.
    instruments: Vec<(u32, u32)>,
    /// `pchannel -> patch` assignments from `perf::DownloadInstrument`.
    channels: BTreeMap<u32, u32>,
}

/// port address -> its downloaded state.
static PORT_STATE: Mutex<BTreeMap<u32, PortState>> = Mutex::new(BTreeMap::new());

/// Record `(patch, coll_doc)` as downloaded on `port` and assign `pchannel`
/// to it when nonzero (pchannel 0 means "just download, don't assign").
fn port_download(port: u32, patch: u32, coll_doc: u32, pchannel: u32) {
    let mut ports = PORT_STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = ports.entry(port).or_default();
    if !st.instruments.contains(&(patch, coll_doc)) {
        st.instruments.push((patch, coll_doc));
    }
    if pchannel != 0 {
        st.channels.insert(pchannel, patch);
    }
}

/// `download_instrument` shared by the performance and port vtable stubs:
/// `inst` is an instrument object (`{vtable, patch, doc}`); record it on
/// `port` and hand back a downloaded-instrument object.
fn port_download_instrument(
    ctx: &mut Context,
    port: u32,
    inst: u32,
    pchannel: u32,
    pp_downloaded: u32,
) -> u32 {
    let patch = crate::Ptr::<u32>::new(inst.wrapping_add(4))
        .read(&ctx.memory)
        .unwrap_or(0);
    let doc = crate::Ptr::<u32>::new(inst.wrapping_add(8))
        .read(&ctx.memory)
        .unwrap_or(0);
    port_download(port, patch, doc, pchannel);
    if pp_downloaded != 0 {
        let vtable = downloaded::get_vtable(ctx);
        let Some(obj) = new_object(ctx, vtable) else {
            return E_OUTOFMEMORY;
        };
        if crate::Ptr::<u32>::new(pp_downloaded)
            .write(&mut ctx.memory, obj)
            .is_none()
        {
            return E_POINTER;
        }
    }
    S_OK
}

/// The band/track download path: `coll_doc`'s `find_index` match for
/// `patch` goes to `perf`'s port on `pchannel`. Returns the matched
/// region count for logging.
fn download_band_instrument(perf: u32, coll_doc: u32, patch: u32, pchannel: u32) -> Option<usize> {
    let regions = {
        let docs = docs();
        docs.get(&coll_doc)
            .and_then(|d| collection::find_index(d, patch))
            .map(|i| docs[&coll_doc].instruments[i].regions.len())
    }?;
    let port = perf_port(perf);
    port_download(port, patch, coll_doc, pchannel);
    Some(regions)
}

/// Download a band's instrument list onto `perf`'s port: each `DMRF` file
/// reference resolves to a loaded collection doc; the `bins` patch and
/// `dwPChannel` are recorded on the port.
fn download_instruments(ctx: &mut Context, perf: u32, instruments: &[band::DmbdInstrument]) {
    for inst in instruments {
        if inst.file_name.is_empty() {
            continue;
        }
        let Some(coll) = collection_doc(ctx, &inst.file_name) else {
            log::debug!("dmusic instrument file={:?} unresolved", inst.file_name);
            continue;
        };
        match download_band_instrument(perf, coll, inst.patch, inst.channel) {
            Some(regions) => log::debug!(
                "dmusic instrument {:?} patch={:#x} pchannel={:#x} regions={regions} downloaded",
                inst.file_name,
                inst.patch,
                inst.channel
            ),
            None => log::debug!(
                "dmusic instrument {:?} patch={:#x} not found in collection",
                inst.file_name,
                inst.patch
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Sequencer + soft synth: `PlaySegment` schedules a style pattern's notes and
// `mix_frames` (called from `dsound`'s mixer) renders the notes through the
// port's downloaded DLS waves straight into the host mix.
// ---------------------------------------------------------------------------

/// Host mix rate — dsound's `HOST_RATE`.
const SYNTH_RATE: u64 = 44100;

/// One scheduled note, in output frames from segment start.
#[derive(Clone)]
struct Event {
    /// Frame the note fires at.
    frame: u64,
    /// Frame duration.
    dur: u64,
    /// The resolved MIDI pitch the DLS region selects on.
    pitch: u8,
    /// Velocity.
    vel: u8,
    /// `prfc` channel the part plays on.
    pchannel: u32,
}

/// A scheduled channel-automation event — a `crve` curve's value change
/// on one pchannel at one output frame.
#[derive(Clone)]
struct CurveEvent {
    /// Frame the change applies at.
    frame: u64,
    /// `prfc` channel it targets.
    pchannel: u32,
    /// `DMUS_CURVET_*`: 3 pitch bend, 4 MIDI CC.
    etype: u8,
    /// CC number for `DMUS_CURVET_CCCURVE`.
    cc: u8,
    /// The value being set (14-bit for bends, 7-bit for CCs).
    value: i16,
}

/// Per-pchannel automation state — the last values curves set.
#[derive(Clone, Copy)]
struct Chan {
    /// 14-bit pitch bend; 8192 = center.
    bend: u16,
    /// CC1 modulation wheel (0..127).
    cc1: u8,
    /// CC7 channel volume.
    vol: u8,
    /// CC10 pan (0 left .. 127 right; 64 = center).
    pan: u8,
}

impl Default for Chan {
    fn default() -> Self {
        Chan {
            bend: 8192,
            cc1: 0,
            vol: 127,
            pan: 64,
        }
    }
}

impl Chan {
    /// Playback-rate multiplier for the bend (±2 semitones over the
    /// 14-bit bend range).
    fn bend_mult(&self) -> f64 {
        2f64.powf((self.bend as f64 - 8192.0) / 8192.0 / 6.0)
    }
}

/// Voice-shaping parameters a region's (and its instrument's) `art1`
/// connection blocks resolve to. DLS Level 1 semantics: a `SRC_NONE`
/// connection sets the destination parameter outright; a modulator source
/// contributes `source_out * scale`, scaled again by the control's 0..1
/// value. All scales arrive 16.16-fixed-point in a per-destination unit:
/// TCENT timecents, PCENT pitch cents, GCENT centibels, PERCENT 0.01%.
struct Art {
    /// `CONN_DST_PAN` absolute position, -1 (left) .. 1 (right).
    pan: Option<f32>,
    /// `CONN_DST_ATTENUATION` absolute gain trim in dB.
    gain_db: f32,
    /// EG1 volume envelope: attack/decay/release seconds, sustain 0..=1.
    attack: f32,
    decay: f32,
    sustain: f32,
    release: f32,
    /// KEYONVELOCITY→attack scale, timecents per unit of velocity 0..1.
    vel_attack_tc: f32,
    /// LFO shape: frequency Hz and start delay seconds (absent unless a
    /// connection set them; spec defaults 5 Hz / 10 ms apply at use).
    lfo_freq: Option<f32>,
    lfo_delay: Option<f32>,
    /// LFO→pitch depth in cents: the uncontrolled part plus the part
    /// scaled by the channel's CC1 wheel.
    lfo_pitch: f32,
    lfo_pitch_cc1: f32,
    /// LFO→gain depth as a linear fraction, same split.
    lfo_gain: f32,
    lfo_gain_cc1: f32,
    /// EG2 modulation envelope and its pitch depth in cents.
    eg2_attack: f32,
    eg2_decay: f32,
    eg2_sustain: f32,
    eg2_release: f32,
    eg2_pitch: f32,
    /// KEYNUMBER→EG2-decay scale, timecents per unit of key 0..1.
    key_eg2_decay_tc: f32,
}

impl Default for Art {
    fn default() -> Self {
        Art {
            pan: None,
            gain_db: 0.0,
            attack: 0.0,
            decay: 0.0,
            sustain: 1.0,
            release: 0.0,
            vel_attack_tc: 0.0,
            lfo_freq: None,
            lfo_delay: None,
            lfo_pitch: 0.0,
            lfo_pitch_cc1: 0.0,
            lfo_gain: 0.0,
            lfo_gain_cc1: 0.0,
            eg2_attack: 0.0,
            eg2_decay: 0.0,
            eg2_sustain: 1.0,
            eg2_release: 0.0,
            eg2_pitch: 0.0,
            key_eg2_decay_tc: 0.0,
        }
    }
}

/// A 16.16-fixed-point timecent value in seconds, bounded so a malformed
/// connection cannot schedule an hour-long attack.
fn tcent(scale: i32) -> f32 {
    (2f64.powf(scale as f64 / (65536.0 * 1200.0)) as f32).clamp(0.0, 120.0)
}

/// Merge an instrument's and a region's connection lists — region
/// connections are applied after the instrument's, so absolute
/// destinations override and modulator contributions accumulate.
fn articulation(inst: &DlsInstrument, region: &DlsRegion) -> Art {
    let mut art = Art::default();
    for c in inst.art.iter().chain(region.art.iter()) {
        let s = c.scale as f32 / 65536.0;
        match (c.src, c.dst) {
            // CONN_SRC_NONE absolute destinations.
            (0, 0x0004) => art.pan = Some((s / 10000.0).clamp(-1.0, 1.0)),
            (0, 0x0001) => art.gain_db += s / 100.0,
            (0, 0x0206) => art.attack = tcent(c.scale),
            (0, 0x0207) => art.decay = tcent(c.scale),
            (0, 0x0209) => art.release = tcent(c.scale),
            (0, 0x020a) => art.sustain = (s / 10000.0).clamp(0.0, 1.0),
            (0, 0x0104) => art.lfo_freq = Some(2f32.powf(s / 1200.0).clamp(0.01, 20.0)),
            (0, 0x0105) => art.lfo_delay = Some(tcent(c.scale)),
            (0, 0x030a) => art.eg2_attack = tcent(c.scale),
            (0, 0x030b) => art.eg2_decay = tcent(c.scale),
            (0, 0x030d) => art.eg2_release = tcent(c.scale),
            (0, 0x030e) => art.eg2_sustain = (s / 10000.0).clamp(0.0, 1.0),
            // CONN_SRC_LFO modulation depths; CONN_SRC_CC1 control gates
            // the amount by the modulation wheel.
            (0x0001, 0x0003) if c.ctl == 0x0081 => art.lfo_pitch_cc1 += s,
            (0x0001, 0x0003) => art.lfo_pitch += s,
            (0x0001, 0x0001) if c.ctl == 0x0081 => {
                art.lfo_gain_cc1 += (10f32.powf(s.abs() / 2000.0) - 1.0).copysign(s)
            }
            (0x0001, 0x0001) => art.lfo_gain += (10f32.powf(s.abs() / 2000.0) - 1.0).copysign(s),
            // CONN_SRC_EG2 pitch envelope depth (cents).
            (0x0005, 0x0003) => art.eg2_pitch += s,
            // Velocity/key tracking of envelope times, in timecents.
            (0x0002, 0x0206) => art.vel_attack_tc = s,
            (0x0003, 0x030b) => art.key_eg2_decay_tc = s,
            _ => {}
        }
    }
    art
}

/// A DLS-style envelope generator: linear ramps through attack, decay,
/// sustain, and release stages.
#[derive(Clone, Copy)]
struct Eg {
    /// Current output level, 0..=1.
    level: f32,
    /// Stage: 0 attack, 1 decay, 2 sustain, 3 release, 4 closed.
    stage: u8,
    /// Per-frame level increments for attack and decay; the release
    /// increment derives from the level held at note-off.
    attack_inc: f32,
    decay_inc: f32,
    /// Release time in seconds and its resolved per-frame increment.
    release_s: f32,
    release_inc: f32,
    /// Sustain level the decay targets.
    sustain: f32,
}

impl Eg {
    fn new(attack_s: f32, decay_s: f32, sustain: f32, release_s: f32) -> Eg {
        Eg {
            level: 0.0,
            stage: 0,
            attack_inc: if attack_s > 0.0 {
                1.0 / (attack_s * SYNTH_RATE as f32)
            } else {
                f32::INFINITY
            },
            decay_inc: if decay_s > 0.0 {
                (1.0 - sustain).max(0.0) / (decay_s * SYNTH_RATE as f32)
            } else {
                f32::INFINITY
            },
            release_s,
            release_inc: f32::INFINITY,
            sustain: sustain.clamp(0.0, 1.0),
        }
    }

    /// Note-off: enter the release stage from the current level. A zero
    /// release time closes on the next step, matching a hard cut.
    fn release(&mut self) {
        if self.stage < 3 {
            self.stage = 3;
            self.release_inc = if self.release_s > 0.0 {
                self.level / (self.release_s * SYNTH_RATE as f32)
            } else {
                f32::INFINITY
            };
        }
    }

    /// Advance one output frame; returns false once the envelope closed.
    fn step(&mut self) -> bool {
        match self.stage {
            0 => {
                self.level += self.attack_inc;
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.stage = 1;
                }
            }
            1 => {
                self.level -= self.decay_inc;
                if self.level <= self.sustain {
                    self.level = self.sustain;
                    self.stage = 2;
                }
            }
            2 => {}
            _ => {
                self.level -= self.release_inc;
                if self.level <= 0.0 {
                    self.level = 0.0;
                    self.stage = 4;
                    return false;
                }
            }
        }
        true
    }
}

/// A sounding note: a DLS wave resampled into the mix, shaped by the
/// region's articulation (volume envelope, modulation LFO, pitch EG).
struct Voice {
    /// Collection doc key holding the wave pool.
    doc: u32,
    /// Index into `Doc::waves`.
    wave: usize,
    /// Fractional source position and per-output-frame step.
    pos: f64,
    step: f64,
    /// `step` with channel bend and modulation removed — both re-derive
    /// from it.
    base_step: f64,
    /// Channel bend multiplier the last bend/curve applied.
    bend: f64,
    /// Output frames until note-off releases the envelopes.
    hold: u64,
    /// Set once the envelope closed or the wave data ran out.
    done: bool,
    /// Velocity gain (before channel volume and envelope).
    vel_gain: f32,
    /// Channel volume gain currently applied.
    vol_gain: f32,
    /// Resting pan 0..1 the region's authored offset picks; CC10 curves
    /// re-derive `pan` from it.
    pan_center: f32,
    /// Pan position 0.0 left .. 1.0 right.
    pan: f32,
    /// `prfc` channel the note plays on — curves on it steer the voice.
    pchannel: u32,
    /// EG1 volume envelope.
    eg1: Eg,
    /// EG2 pitch envelope plus its depth in cents at level 1.
    eg2: Option<Eg>,
    eg2_pitch: f32,
    /// LFO: radians per output frame, current phase, delay frames left.
    lfo_inc: f32,
    lfo_phase: f32,
    lfo_delay: u64,
    /// LFO depths: pitch cents and linear gain fraction, each split into
    /// a free part and a CC1-wheel-scaled part.
    lfo_pitch: f32,
    lfo_pitch_cc1: f32,
    lfo_gain: f32,
    lfo_gain_cc1: f32,
    /// CC1 value the depths were last resolved against.
    cc1: u8,
}

/// A playing segment's synth state.
struct Playing {
    /// `doc_of` the playing segment (for `IsPlaying`).
    seg: u32,
    /// `doc_of` the style document the events were scheduled from — kept
    /// so each lap can re-pick part variations.
    sty: u32,
    /// `doc_of` the document the chord context comes from — the segment
    /// itself, or the parent song segment for a motif.
    chord_doc: u32,
    /// The performance's port — the instruments downloaded on it are what
    /// note events play through.
    port: u32,
    /// Segment tempo in bpm.
    tempo: f64,
    /// `GetMotif` index for motif segments.
    motif: Option<u32>,
    /// Segment-time cursor in output frames — the position on the
    /// segment's music timeline (starts at `segh` `mtPlayStart`, wraps
    /// within the `mtLoopStart`..`mtLoopEnd` range).
    elapsed: u64,
    /// Cursor in output frames within the current pattern lap
    /// (`elapsed mod loop_frames` — the pattern grid is absolute).
    pos: u64,
    /// Pattern length in output frames; 0 = the pattern plays once.
    loop_frames: u64,
    /// `segh` `mtLoopStart`/`mtLoopEnd` in output frames; `loop_end` 0
    /// means no loop bound (loop the whole pattern indefinitely).
    loop_start: u64,
    loop_end: u64,
    /// `segh` `mtLength` in output frames; 0 = unbounded.
    seg_end: u64,
    /// `segh`/`SetRepeats` repeat count (0xffffffff = infinite).
    repeats: u32,
    /// PlaySegment dwFlags & DMUS_SEGF_SECONDARY (0x80): a secondary
    /// segment rides the primary's beat/chord context and never serves
    /// as the alignment reference for other segments.
    secondary: bool,
    /// Output frames of silence before the segment cursor starts —
    /// DMUS_SEGF_BEAT resolves the start to the next beat boundary of
    /// the primary already playing.
    start_delay: u64,
    /// How many times the pattern has wrapped.
    laps: u32,
    /// How many times the loop range has wrapped — what `repeats` counts.
    passes: u32,
    /// Events sorted by `frame`.
    events: Vec<Event>,
    /// Next event to trigger.
    next: usize,
    /// Channel-automation events sorted by `frame`.
    curves: Vec<CurveEvent>,
    /// Next curve to apply.
    next_curve: usize,
    /// Live voices.
    voices: Vec<Voice>,
    /// Per-pchannel automation state — persists across laps.
    chan: BTreeMap<u32, Chan>,
}

/// Segments the sequencer is currently rendering.
static PLAYING: Mutex<Vec<Playing>> = Mutex::new(Vec::new());

/// `style::GetMotif` returns segments that share the style's document; this
/// records which motif index each returned object picked.
static SEG_MOTIF: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

/// `segment::SetRepeats` records the repeat count per segment object —
/// segments sharing a doc (motifs) must not write it back into the shared
/// `Doc`.
static SEG_REPEATS: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

/// Sample `voice`'s wave at its current position: `None` once the wave's
/// data runs out (or past the loop end for non-looping regions).
fn wave_sample(doc: &Doc, voice: &mut Voice) -> Option<f32> {
    let wave = doc.waves.get(voice.wave)?;
    let stride = (wave.bits.max(8) / 8) as usize * wave.channels.max(1) as usize;
    let frames = wave.data_len / stride;
    let mut i = voice.pos as usize;
    if i >= frames {
        match wave.wave_loop {
            Some((start, len)) if len > 0 => {
                let loop_frames = (start + len) as usize;
                if i >= loop_frames {
                    voice.pos -= len as f64;
                    i = voice.pos as usize;
                }
                if i >= frames || i >= loop_frames {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let base = wave.data_off + i * stride;
    let s = if wave.bits >= 16 {
        i16::from_le_bytes(doc.data[base..base + 2].try_into().ok()?) as f32 / 32768.0
    } else {
        (*doc.data.get(base)? as f32 - 128.0) / 128.0
    };
    Some(s)
}

/// Start a voice for `event` on `seg`'s port: pchannel → patch → instrument
/// → region (key range) → pooled wave.
fn spawn_voice(seg: &mut Playing, event: &Event, docs: &BTreeMap<u32, Doc>) {
    let ports = PORT_STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(st) = ports.get(&seg.port) else {
        return;
    };
    // pchannel → patch; fall back to the first download when the pattern's
    // channel was never assigned (parts the band has no instrument for).
    let patch = st
        .channels
        .get(&event.pchannel)
        .copied()
        .or_else(|| st.instruments.first().map(|(p, _)| *p));
    let Some(patch) = patch else { return };
    let Some((_, coll_doc)) = st.instruments.iter().find(|(p, _)| *p == patch) else {
        return;
    };
    let coll_doc = *coll_doc;
    drop(ports);
    let Some(doc) = docs.get(&coll_doc) else {
        return;
    };
    let Some(inst) = collection::find_index(doc, patch).map(|i| &doc.instruments[i]) else {
        return;
    };
    let region = inst
        .regions
        .iter()
        .find(|r| r.key_lo <= event.pitch as u16 && event.pitch as u16 <= r.key_hi)
        .or_else(|| inst.regions.first());
    let Some(region) = region else { return };
    let Some(wave) = doc
        .waves
        .iter()
        .position(|w| w.table_index == region.wave_index)
    else {
        return;
    };
    let w = &doc.waves[wave];
    // DLS tuning: unity note + fine tune (cents) → playback rate.
    let cents = (event.pitch as f64 - region.unity_note as f64) * 100.0 + region.fine_tune as f64;
    let base_step = w.rate as f64 * 2f64.powf(cents / 1200.0) / SYNTH_RATE as f64;
    let chan = *seg.chan.get(&event.pchannel).unwrap_or(&Chan::default());
    let bend = chan.bend_mult();
    if event.dur == 0 || seg.voices.len() >= 64 {
        return;
    }
    let art = articulation(inst, region);
    // Velocity→attack and key→EG2-decay scale their times in the log
    // domain: time *= 2^(tc * input / 1200).
    let attack = if art.vel_attack_tc != 0.0 {
        art.attack * 2f32.powf(art.vel_attack_tc * (event.vel as f32 / 127.0) / 1200.0)
    } else {
        art.attack
    };
    let eg2 = (art.eg2_pitch != 0.0).then(|| {
        let decay = if art.key_eg2_decay_tc != 0.0 {
            art.eg2_decay * 2f32.powf(art.key_eg2_decay_tc * (event.pitch as f32 / 127.0) / 1200.0)
        } else {
            art.eg2_decay
        };
        Eg::new(art.eg2_attack, decay, art.eg2_sustain, art.eg2_release)
    });
    let lfo_on = art.lfo_pitch != 0.0
        || art.lfo_pitch_cc1 != 0.0
        || art.lfo_gain != 0.0
        || art.lfo_gain_cc1 != 0.0;
    let pan_center = 0.5 + art.pan.unwrap_or(0.0) * 0.5;
    seg.voices.push(Voice {
        doc: coll_doc,
        wave,
        pos: 0.0,
        step: base_step * bend,
        base_step,
        bend,
        // The envelope release rings out past note-off; a wave's own end
        // still stops the voice through `wave_sample`.
        hold: event.dur,
        done: false,
        // wsmp attenuation is 1/65536 dB — negative values quiet the wave;
        // the region's absolute gain trim composes on top.
        vel_gain: event.vel as f32 / 127.0
            * 0.35
            * 10f32.powf(w.atten as f32 / (65536.0 * 20.0))
            * 10f32.powf(art.gain_db / 20.0),
        vol_gain: chan.vol as f32 / 127.0,
        pan_center,
        pan: (pan_center + chan.pan as f32 / 127.0 - 0.5).clamp(0.0, 1.0),
        pchannel: event.pchannel,
        eg1: Eg::new(attack, art.decay, art.sustain, art.release),
        eg2,
        eg2_pitch: art.eg2_pitch,
        lfo_inc: if lfo_on {
            art.lfo_freq.unwrap_or(5.0) * std::f32::consts::TAU / SYNTH_RATE as f32
        } else {
            0.0
        },
        lfo_phase: 0.0,
        lfo_delay: (art.lfo_delay.unwrap_or(0.010) * SYNTH_RATE as f32) as u64,
        lfo_pitch: art.lfo_pitch,
        lfo_pitch_cc1: art.lfo_pitch_cc1,
        lfo_gain: art.lfo_gain,
        lfo_gain_cc1: art.lfo_gain_cc1,
        cc1: chan.cc1,
    });
}

/// Apply one channel-automation event: record the channel state and
/// retune/rebalance every voice currently sounding on it.
fn apply_curve(seg: &mut Playing, ev: &CurveEvent) {
    let chan = seg.chan.entry(ev.pchannel).or_default();
    match ev.etype {
        // DMUS_CURVET_PBCURVE: 14-bit bend, 8192 = center.
        3 => chan.bend = ev.value.clamp(0, 16383) as u16,
        // DMUS_CURVET_CCCURVE: a MIDI controller set.
        4 => match ev.cc {
            1 => chan.cc1 = ev.value.clamp(0, 127) as u8,
            7 => chan.vol = ev.value.clamp(0, 127) as u8,
            10 => chan.pan = ev.value.clamp(0, 127) as u8,
            _ => return,
        },
        _ => return,
    }
    let chan = *chan;
    for v in seg.voices.iter_mut().filter(|v| v.pchannel == ev.pchannel) {
        v.bend = chan.bend_mult();
        v.step = v.base_step * v.bend;
        v.vol_gain = chan.vol as f32 / 127.0;
        v.pan = (v.pan_center + chan.pan as f32 / 127.0 - 0.5).clamp(0.0, 1.0);
        v.cc1 = chan.cc1;
    }
}

/// The variation a part plays on `lap`: `DMUS_VARIATIONT_SEQUENTIAL`
/// steps through the enabled variations in order starting at the first;
/// `RANDOM` picks one per lap by a deterministic hash of the segment,
/// lock key and lap (DirectMusic's random pick needs only variety, not
/// entropy). Returns the selected variation's note bitmask.
fn variation_mask(part: &StyPart, mode: u8, key: u32, lap: u32) -> u32 {
    // The enabled variations are the bits the part's notes claim.
    // All-ones notes are members of every variation and define none.
    let mut bits = 0u32;
    for n in &part.notes {
        if n.variation != u32::MAX {
            bits |= n.variation;
        }
    }
    if bits == 0 {
        return u32::MAX;
    }
    let mut enabled = [0u32; 32];
    let mut n = 0;
    for bit in 0..32 {
        if bits >> bit & 1 == 1 {
            enabled[n] = 1 << bit;
            n += 1;
        }
    }
    let enabled = &enabled[..n];
    let idx = if mode == 1 || mode >= 3 {
        // RANDOM (and the DX8 random flavors): hash (seg, lock, lap).
        let mut h = key.wrapping_mul(0x9e37_79b1) ^ lap.wrapping_mul(0x85eb_ca77);
        h ^= h >> 16;
        h = h.wrapping_mul(0x7feb_352d);
        h ^= h >> 15;
        h as usize % n
    } else {
        lap as usize % n
    };
    enabled[idx]
}

/// A pattern's scheduled events for one lap: each part's notes whose
/// `dwVariation` includes the part's selected variation, resolved to MIDI
/// pitches against the segment's chords.
fn pattern_events(
    sty: &Doc,
    pattern: &StyPattern,
    chords: &[SegChord],
    tempo: f64,
    seg: u32,
    lap: u32,
    tick_base: i32,
) -> Vec<Event> {
    let mut events = Vec::new();
    for (pi, pref) in pattern.parts.iter().enumerate() {
        let Some(part) = sty.parts.iter().find(|p| p.id == pref.part_id) else {
            continue;
        };
        // Parts sharing a variation-lock id pick the same index; other
        // parts key on their ordinal.
        let key = if pref.lock & 0x7f != 0 {
            (pref.lock & 0x7f) as u32
        } else {
            pi as u32 ^ seg
        };
        let vmask = variation_mask(part, pref.variation_mode, key, lap);
        // mtGridStart counts the part's grids, but nTimeOffset and
        // mtDuration are MUSIC_TIME ticks (768 per quarter note).
        let ticks_per_grid = 768 / part.grids_per_beat.max(1) as i64;
        for n in &part.notes {
            if n.variation & vmask == 0 {
                continue;
            }
            let tick = (n.grid_start as i64 * ticks_per_grid + n.time_offset as i64).max(0);
            // The note's play mode overrides the part's unless it is 0
            // (fixed) or NONE (inherit).
            let mode = if n.playmode == 0 || n.playmode == PM_NONE {
                part.playmode
            } else {
                n.playmode
            };
            // Chords resolve at the note's segment tick: the lap's base
            // tick plus the note's pattern position.
            let sub = active_subchord(chords, tick_base + tick as i32, pref.level);
            let Some(pitch) = music_value_pitch(n.music_value, mode, &sub) else {
                continue;
            };
            let pitch = inversion_fold(pitch, part.invert_lower, part.invert_upper, &sub);
            // DirectMusic folds out-of-range notes back by octaves
            // (DMUS_S_UP/DOWN_OCTAVE) rather than clamping them.
            let mut p = pitch;
            while p > 127 {
                p -= 12;
            }
            while p < 0 {
                p += 12;
            }
            let pitch = p.clamp(0, 127) as u8;
            let sec = tick as f64 / 768.0 / (tempo / 60.0);
            let dur_sec = n.duration.max(0) as f64 / 768.0 / (tempo / 60.0);
            events.push(Event {
                frame: (sec * SYNTH_RATE as f64) as u64,
                dur: (dur_sec * SYNTH_RATE as f64) as u64,
                pitch,
                vel: n.velocity,
                pchannel: pref.pchannel,
            });
        }
    }
    events.sort_by_key(|e| e.frame);
    events
}

/// A pattern's channel-automation events for one lap: each part's `crve`
/// curves whose `dwVariation` covers the part's selected variation, as
/// value-set events on the part's pchannel. Step curves emit one event;
/// ramps emit their start then their end; a `DMUS_CURVE_RESET` curve also
/// emits `nResetValue` `mtResetDuration` ticks after it ends.
fn pattern_curves(
    sty: &Doc,
    pattern: &StyPattern,
    tempo: f64,
    seg: u32,
    lap: u32,
) -> Vec<CurveEvent> {
    let mut curves = Vec::new();
    let tick_frame = |t: i64| (t.max(0) as f64 / 768.0 / (tempo / 60.0) * SYNTH_RATE as f64) as u64;
    for (pi, pref) in pattern.parts.iter().enumerate() {
        let Some(part) = sty.parts.iter().find(|p| p.id == pref.part_id) else {
            continue;
        };
        if part.curves.is_empty() {
            continue;
        }
        let key = if pref.lock & 0x7f != 0 {
            (pref.lock & 0x7f) as u32
        } else {
            pi as u32 ^ seg
        };
        let vmask = variation_mask(part, pref.variation_mode, key, lap);
        let ticks_per_grid = 768 / part.grids_per_beat.max(1) as i64;
        for c in &part.curves {
            if c.variation & vmask == 0 {
                continue;
            }
            let start = c.grid_start as i64 * ticks_per_grid + c.time_offset as i64;
            let mut push = |frame: i64, value: i16| {
                curves.push(CurveEvent {
                    frame: tick_frame(frame),
                    pchannel: pref.pchannel,
                    etype: c.etype,
                    cc: c.cc,
                    value,
                });
            };
            push(start, c.start);
            if c.end != c.start {
                push(start + c.duration as i64, c.end);
            }
            if c.flags & 1 != 0 && c.reset_duration > 0 {
                push(start + c.duration as i64 + c.reset_duration as i64, c.reset);
            }
        }
    }
    curves.sort_by_key(|e| e.frame);
    curves
}

/// The tempo in force at `tick`: the last `tetr` item at or before it,
/// else the segment's first tempo.
fn tempo_at(doc: &Doc, tick: i32) -> f64 {
    doc.tempos
        .iter()
        .rfind(|t| t.0 <= tick)
        .map(|t| t.1)
        .unwrap_or(doc.tempo)
}

/// The groove level and range in force at `tick`: the last groove command
/// at or before it (`(0, 0)` when the segment has no command track).
fn groove_at(doc: &Doc, tick: i32) -> (i32, i32) {
    doc.commands
        .iter()
        .rfind(|c| c.time <= tick)
        .map(|c| (c.groove as i32, c.range as i32))
        .unwrap_or((0, 0))
}

/// The pattern a segment plays at `groove`: the `motif`-th `mtfs`-flagged
/// pattern for a motif segment; otherwise a normal (non-embellishment)
/// pattern whose groove range intersects `[groove, groove + range]` — DX7
/// repeat behavior is random among the eligible set, which a
/// per-(seg,groove) hash keeps stable for a given groove. Falls back to
/// the busiest normal pattern when nothing matches.
fn pick_pattern(
    sty: &Doc,
    motif: Option<u32>,
    groove: i32,
    range: i32,
    seg: u32,
) -> Option<&StyPattern> {
    match motif {
        Some(i) => sty.patterns.iter().filter(|p| p.motif).nth(i as usize),
        None => {
            let eligible: Vec<&StyPattern> = sty
                .patterns
                .iter()
                .filter(|p| {
                    p.embellishment == 0
                        && p.groove_bottom as i32 <= groove + range
                        && p.groove_top as i32 >= groove
                })
                .collect();
            if !eligible.is_empty() {
                let mut h =
                    seg.wrapping_mul(0x9e37_79b1) ^ (groove as u32).wrapping_mul(0x85eb_ca77);
                h ^= h >> 15;
                return Some(eligible[h as usize % eligible.len()]);
            }
            sty.patterns
                .iter()
                .filter(|p| p.embellishment == 0)
                .max_by_key(|p| {
                    p.parts
                        .iter()
                        .filter_map(|pr| sty.parts.iter().find(|x| x.id == pr.part_id))
                        .map(|x| x.notes.len())
                        .sum::<usize>()
                })
                .or_else(|| sty.patterns.first())
        }
    }
}

/// Sequence-track notes that fall inside the lap starting at `lap_tick`,
/// converted to lap-relative events at `tempo` bpm.
fn seq_events(seq: &[SegEvent], lap_tick: i32, lap_ticks: i32, tempo: f64) -> Vec<Event> {
    let tick_frame =
        |t: i64| -> u64 { (t.max(0) as f64 / 768.0 / (tempo / 60.0) * SYNTH_RATE as f64) as u64 };
    seq.iter()
        .filter(|e| e.tick >= lap_tick && e.tick < lap_tick + lap_ticks)
        .map(|e| Event {
            frame: tick_frame((e.tick - lap_tick) as i64),
            dur: tick_frame(e.dur as i64),
            pitch: e.pitch,
            vel: e.vel,
            pchannel: e.pchannel,
        })
        .collect()
}

/// A pattern's loop length in output frames at `tempo` bpm; 0 when the
/// pattern has no measures (plays once).
fn pattern_loop_frames(pattern: &StyPattern, tempo: f64) -> u64 {
    if pattern.measures == 0 {
        return 0;
    }
    let loop_grids = pattern.measures as f64 * pattern.measure_grids as f64;
    (loop_grids / pattern.grids_per_beat.max(1) as f64 / (tempo / 60.0) * SYNTH_RATE as f64) as u64
}

/// The `segh` playback window in music ticks: `mtPlayStart`,
/// `mtLoopStart`, `mtLoopEnd`, `mtLength`. A zero `loop_end` loops the
/// whole segment; a zero `length` plays unboundedly (motifs).
type SegTiming = (u32, u32, u32, u32);

/// `tick` music ticks to output frames at `tempo` bpm.
fn tick_frames(tick: i64, tempo: f64) -> u64 {
    (tick.max(0) as f64 / 768.0 / (tempo / 60.0) * SYNTH_RATE as f64) as u64
}

/// `frame` output frames back to music ticks at `tempo` bpm.
fn frame_ticks(frame: u64, tempo: f64) -> i32 {
    (frame as f64 / SYNTH_RATE as f64 * (tempo / 60.0) * 768.0) as i32
}

/// Build the synth state for a segment playing `sty`'s best pattern at
/// `tempo` bpm on `port`. `chords` is the segment's chord track (empty
/// when it has none — notes then resolve against the default chord).
/// `timing` is the `segh` playback window; the segment cursor starts at
/// `mtPlayStart` and loops `mtLoopStart..mtLoopEnd`.
fn build_playing(
    seg: u32,
    port: u32,
    tempo: f64,
    sty_key: u32,
    sty: &Doc,
    chord_doc: u32,
    chords: &[SegChord],
    seq: &[SegEvent],
    groove: (i32, i32),
    motif: Option<u32>,
    repeats: u32,
    timing: SegTiming,
) -> Option<Playing> {
    let (play_start, loop_start, loop_end, length) = timing;
    let pattern = pick_pattern(sty, motif, groove.0, groove.1, seg)?;
    let loop_frames = pattern_loop_frames(pattern, tempo);
    let pat_ticks = if loop_frames == 0 {
        i64::MAX / 2
    } else {
        frame_ticks(loop_frames, tempo) as i64
    };
    // The pattern grid is absolute: the lap containing mtPlayStart
    // starts at the pattern boundary at or below it.
    let base0 = play_start as i64 - (play_start as i64).rem_euclid(pat_ticks);
    let mut events = pattern_events(sty, pattern, chords, tempo, seg, 0, base0 as i32);
    let mut curves = pattern_curves(sty, pattern, tempo, seg, 0);
    // Sequence-track notes are absolute segment ticks — the first pass
    // covers [play_start, end of the containing lap).
    events.extend(seq_events(
        seq,
        play_start as i32,
        (base0 + pat_ticks - play_start as i64).min(i32::MAX as i64) as i32,
        tempo,
    ));
    events.sort_by_key(|e| e.frame);
    curves.sort_by_key(|e| e.frame);
    if events.is_empty() {
        return None;
    }
    log::debug!(
        "dmusic playing seg={seg:#x} pattern={:?} events={} curves={} loop={}f tempo={tempo}",
        pattern.name,
        events.len(),
        curves.len(),
        loop_frames
    );
    // Normalize the loop window: mtLoopEnd 0 or past mtLength means the
    // loop covers the whole segment; mtLength 0 leaves it unbounded.
    let mut loop_end = loop_end;
    if loop_end == 0 || (length != 0 && loop_end > length) {
        loop_end = length;
    }
    let elapsed = tick_frames(play_start as i64, tempo);
    let pos = if loop_frames != 0 {
        elapsed % loop_frames
    } else {
        elapsed
    };
    Some(Playing {
        seg,
        sty: sty_key,
        chord_doc,
        port,
        tempo,
        motif,
        elapsed,
        pos,
        loop_frames,
        loop_start: tick_frames(loop_start as i64, tempo),
        loop_end: tick_frames(loop_end as i64, tempo),
        seg_end: tick_frames(length as i64, tempo),
        repeats,
        secondary: false,
        start_delay: 0,
        laps: 0,
        passes: 0,
        next: events.partition_point(|e| e.frame < pos),
        events,
        next_curve: curves.partition_point(|c| c.frame < pos),
        curves,
        voices: Vec::new(),
        chan: BTreeMap::new(),
    })
}

/// Turn the segment's style reference into a scheduled event list and start
/// rendering it. Called from `performance::PlaySegment`. Segments come in two
/// shapes: `DMSG` docs whose style track names a `.sty` file, and the segments
/// `style::GetMotif` returns — which share the style doc directly and select a
/// motif pattern.
fn start_playing(ctx: &mut Context, perf: u32, seg: u32, flags: u32) {
    let seg_key = doc_of(ctx, seg);
    let port = perf_port(perf);
    let motif = SEG_MOTIF
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&seg)
        .copied();
    // Resolve the style source while the `docs` lock is held — a `.sty` file
    // name must be resolved by `collection_doc` *after* the lock is dropped,
    // since loading it inserts a new document into the same map.
    enum StyleSrc {
        OwnDoc(u32),
        File(String),
    }
    let (sty_src, tempo, repeats, timing) = {
        let docs = docs();
        let Some(doc) = docs.get(&seg_key) else {
            log::debug!("dmusic PlaySegment seg={seg:#x} doc={seg_key:#x} unloaded");
            return;
        };
        log::debug!(
            "dmusic PlaySegment seg={seg:#x} doc={seg_key:#x} tracks={} instruments={} parts={} patterns={} tempo={} loop={}-{}",
            doc.tracks.len(),
            doc.instruments.len(),
            doc.parts.len(),
            doc.patterns.len(),
            doc.tempo,
            doc.loop_start,
            doc.loop_end
        );
        let repeats = SEG_REPEATS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&seg)
            .copied()
            .unwrap_or(doc.repeats);
        let timing = (doc.play_start, doc.loop_start, doc.loop_end, doc.length);
        if !doc.patterns.is_empty() {
            // A motif segment's doc is the style itself.
            (
                StyleSrc::OwnDoc(seg_key),
                doc.tempo.max(1.0),
                repeats,
                timing,
            )
        } else {
            match doc.tracks.iter().find_map(|t| t.style_file.clone()) {
                Some(f) => (StyleSrc::File(f), doc.tempo.max(1.0), repeats, timing),
                None => return,
            }
        }
    };
    let sty_key = match sty_src {
        StyleSrc::OwnDoc(key) => key,
        StyleSrc::File(f) => match collection_doc(ctx, &f) {
            Some(key) => key,
            None => {
                log::debug!("dmusic segment style {f:?} unresolved");
                return;
            }
        },
    };
    // A motif segment resolves notes against the chord context of the
    // song segment that spawned it — its own style doc has no chord
    // track. The parent is the most recently played primary.
    let chord_doc = if motif.is_some() {
        PLAYING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .rev()
            .find(|p| !p.secondary)
            .map(|p| p.seg)
            .unwrap_or(seg_key)
    } else {
        seg_key
    };
    let playing = {
        let docs = docs();
        let sty = docs.get(&sty_key);
        log::debug!(
            "dmusic   style doc={sty_key:#x} parts={} patterns={} tempo={}",
            sty.map(|s| s.parts.len()).unwrap_or(0),
            sty.map(|s| s.patterns.len()).unwrap_or(0),
            sty.map(|s| s.tempo).unwrap_or(0.0)
        );
        let chords = docs
            .get(&chord_doc)
            .map(|d| d.chords.as_slice())
            .unwrap_or(&[]);
        let groove = docs
            .get(&seg_key)
            .map(|d| groove_at(d, 0))
            .unwrap_or((0, 0));
        let seq = docs.get(&seg_key).map(|d| d.seq.as_slice()).unwrap_or(&[]);
        sty.and_then(|sty| {
            build_playing(
                seg_key, port, tempo, sty_key, sty, chord_doc, chords, seq, groove, motif, repeats,
                timing,
            )
        })
    };
    let Some(mut playing) = playing else { return };
    // DMUS_SEGF_SECONDARY (0x80): rides the primary's context.
    const DMUS_SEGF_SECONDARY: u32 = 0x80;
    // DMUS_SEGF_BEAT (0x1000): start on the next beat boundary of the
    // primary already playing — the performance's beat clock.
    const DMUS_SEGF_BEAT: u32 = 0x1000;
    playing.secondary = flags & DMUS_SEGF_SECONDARY != 0;
    let mut segs = PLAYING.lock().unwrap_or_else(|e| e.into_inner());
    if flags & DMUS_SEGF_BEAT != 0
        && let Some(reference) = segs.iter().rev().find(|p| !p.secondary)
        && reference.tempo > 0.0
    {
        playing.start_delay = beat_delay(reference);
        log::debug!(
            "dmusic PlaySegment beat-align delay={}f",
            playing.start_delay
        );
    }
    log::debug!("dmusic PlaySegment events={}", playing.events.len());
    segs.retain(|p| p.seg != seg_key);
    segs.push(playing);
}

/// Output frames from `reference`'s current position to its next beat
/// boundary — the delay a DMUS_SEGF_BEAT segment waits before starting.
fn beat_delay(reference: &Playing) -> u64 {
    let tick = frame_ticks(reference.elapsed, reference.tempo) as i64;
    let next_beat = tick.div_euclid(768) + 1;
    let boundary = tick_frames(next_beat * 768, reference.tempo);
    boundary.saturating_sub(reference.elapsed)
}

/// Rebuild the event list for the lap starting at the current segment
/// tick: new part variations, the groove level the command track
/// reached, the tempo the tempo track stepped to, and the seq notes
/// landing in the lap's tick window. Called at pattern wraps and at
/// `mtLoopEnd` wraps (which can land mid-lap).
fn rebuild_lap(seg: &mut Playing, docs: &BTreeMap<u32, Doc>) {
    let Some(sty) = docs.get(&seg.sty) else {
        return;
    };
    let chords = docs
        .get(&seg.chord_doc)
        .map(|d| d.chords.as_slice())
        .unwrap_or(&[]);
    // The tick the current lap started at — the segment cursor minus
    // the in-lap position.
    let tick = frame_ticks(seg.elapsed.saturating_sub(seg.pos), seg.tempo);
    let (groove, range, tempo) = docs
        .get(&seg.seg)
        .map(|d| {
            let (g, r) = groove_at(d, tick);
            (g, r, tempo_at(d, tick))
        })
        .unwrap_or((0, 0, seg.tempo));
    // A tempo ramp (multiple tetr items) steps the lap's tempo.
    if tempo > 0.0 {
        seg.tempo = tempo;
    }
    if let Some(pattern) = pick_pattern(sty, seg.motif, groove, range, seg.seg) {
        let mut ev = pattern_events(sty, pattern, chords, seg.tempo, seg.seg, seg.laps, tick);
        let mut cv = pattern_curves(sty, pattern, seg.tempo, seg.seg, seg.laps);
        let new_loop = pattern_loop_frames(pattern, seg.tempo);
        // Sequence-track notes landing in this lap's tick window join
        // its event list.
        let lap_ticks = if new_loop == 0 {
            i32::MAX
        } else {
            frame_ticks(new_loop, seg.tempo)
        };
        if let Some(sdoc) = docs.get(&seg.seg) {
            ev.extend(seq_events(&sdoc.seq, tick, lap_ticks, seg.tempo));
        }
        ev.sort_by_key(|e| e.frame);
        cv.sort_by_key(|e| e.frame);
        if !ev.is_empty() {
            seg.events = ev;
            seg.curves = cv;
            seg.loop_frames = new_loop;
        }
    }
}

/// Mix all playing segments into the dsound chunk — called from
/// `dsound`'s mixer each pump.
pub(crate) fn mix_frames(mixed: &mut [(f32, f32)]) {
    let mut playing = PLAYING.lock().unwrap_or_else(|e| e.into_inner());
    if playing.is_empty() {
        return;
    }
    let docs = docs();
    let len = mixed.len() as u64;
    for seg in playing.iter_mut() {
        // A beat-aligned start holds the segment silent for `start_delay`
        // frames; the cursor advances only by the post-delay span.
        let skip = seg.start_delay.min(len);
        seg.start_delay -= skip;
        let active = len - skip;
        let end = seg.pos + active;
        // Notes and channel curves fire in frame order — a voice spawned
        // mid-chunk picks up the channel state as of its own start frame.
        loop {
            let note = seg.events.get(seg.next).map(|e| e.frame);
            let curve = seg.curves.get(seg.next_curve).map(|c| c.frame);
            match (note, curve) {
                (Some(n), Some(c)) if c <= n => {
                    if c >= end {
                        break;
                    }
                    let ev = seg.curves[seg.next_curve].clone();
                    seg.next_curve += 1;
                    apply_curve(seg, &ev);
                }
                (Some(n), _) => {
                    if n >= end {
                        break;
                    }
                    let event = seg.events[seg.next].clone();
                    seg.next += 1;
                    spawn_voice(seg, &event, &docs);
                }
                (None, Some(c)) => {
                    if c >= end {
                        break;
                    }
                    let ev = seg.curves[seg.next_curve].clone();
                    seg.next_curve += 1;
                    apply_curve(seg, &ev);
                }
                (None, None) => break,
            }
        }
        seg.pos = end;
        seg.elapsed += active;
        // The `segh` loop range: the cursor crossing mtLoopEnd jumps back
        // to mtLoopStart while a repeat remains — which can land
        // mid-lap, so the pattern position and event cursors re-snap.
        if seg.loop_end != 0 && seg.elapsed >= seg.loop_end && seg.passes < seg.repeats {
            seg.passes += 1;
            seg.elapsed = seg.loop_start + (seg.elapsed - seg.loop_end);
            seg.pos = if seg.loop_frames != 0 {
                seg.elapsed % seg.loop_frames
            } else {
                seg.elapsed
            };
            seg.next = seg.events.partition_point(|e| e.frame < seg.pos);
            seg.next_curve = seg.curves.partition_point(|c| c.frame < seg.pos);
            seg.laps += 1;
            rebuild_lap(seg, &docs);
        }
        // Past the loop range with repeats exhausted, the cursor runs
        // out the segment tail to mtLength and stops scheduling.
        if seg.seg_end != 0 && seg.elapsed >= seg.seg_end && seg.passes >= seg.repeats {
            seg.loop_frames = 0;
            seg.events.clear();
            seg.curves.clear();
        }
        while seg.loop_frames != 0 && seg.pos >= seg.loop_frames {
            seg.pos -= seg.loop_frames;
            seg.next = 0;
            seg.next_curve = 0;
            seg.laps += 1;
            if seg.loop_end == 0 && seg.laps > seg.repeats {
                // No loop window (unbounded/motif): repeats count
                // pattern laps. Schedule nothing more; voices already
                // spawned ring out until `left` exhausts them.
                seg.loop_frames = 0;
                break;
            }
            rebuild_lap(seg, &docs);
        }
        for voice in seg.voices.iter_mut() {
            let Some(doc) = docs.get(&voice.doc) else {
                voice.done = true;
                continue;
            };
            for slot in mixed.iter_mut() {
                if voice.done {
                    break;
                }
                // The hold countdown is the note's scheduled duration;
                // note-off releases both envelopes, which then ring out.
                if voice.hold == 0 {
                    voice.eg1.release();
                    if let Some(eg2) = &mut voice.eg2 {
                        eg2.release();
                    }
                } else {
                    voice.hold -= 1;
                }
                if !voice.eg1.step() {
                    voice.done = true;
                    break;
                }
                if let Some(eg2) = &mut voice.eg2 {
                    eg2.step();
                }
                let Some(s) = wave_sample(doc, voice) else {
                    voice.done = true;
                    break;
                };
                let mut gain = voice.vel_gain * voice.vol_gain * voice.eg1.level;
                // Modulation: EG2 pitch and the LFO (after its start
                // delay) bend pitch; the LFO can also swing gain. The CC1
                // wheel scales the cc1-gated depths.
                let mut cents = voice.eg2.map_or(0.0, |e| e.level * voice.eg2_pitch) as f64;
                if voice.lfo_inc != 0.0 {
                    if voice.lfo_delay > 0 {
                        voice.lfo_delay -= 1;
                    } else {
                        let lfo = voice.lfo_phase.sin();
                        voice.lfo_phase += voice.lfo_inc;
                        if voice.lfo_phase >= std::f32::consts::TAU {
                            voice.lfo_phase -= std::f32::consts::TAU;
                        }
                        let cc1 = voice.cc1 as f32 / 127.0;
                        cents += (lfo * (voice.lfo_pitch + voice.lfo_pitch_cc1 * cc1)) as f64;
                        gain *= 1.0 + lfo * (voice.lfo_gain + voice.lfo_gain_cc1 * cc1);
                    }
                }
                if cents != 0.0 {
                    voice.step = voice.base_step * voice.bend * 2f64.powf(cents / 1200.0);
                }
                let s = s * gain;
                // Voices mix in i16 sample units like the DirectSound
                // buffers this chunk already carries; the pan split keeps
                // dual-mono loudness at center.
                slot.0 += s * (1.0 - voice.pan) * 2.0 * 32768.0;
                slot.1 += s * voice.pan * 2.0 * 32768.0;
                voice.pos += voice.step;
            }
        }
        seg.voices.retain(|v| !v.done);
    }
    playing.retain(|s| s.loop_frames != 0 || s.next < s.events.len() || !s.voices.is_empty());
}

/// `IDirectMusicDownloadedInstrument`: the token `DownloadInstrument` hands
/// back. IUnknown-only on the vtable like the real one.
pub mod downloaded {
    use super::*;

    query_interface!(QueryInterface_stub, &[IID_IDirectMusicDownloadedInstrument]);

    vtable!(
        DOWNLOADED_VTABLE,
        get_vtable,
        0xfafb_0000,
        [QueryInterface_stub, AddRef_stub, Release_stub]
    );
}

pub mod port {
    use super::*;

    query_interface!(QueryInterface_stub, &[IID_IDirectMusicPort]);
    stub!(PlayBuffer_stub, 2);
    stub!(SetReadNotificationHandle_stub, 2);
    stub!(Read_stub, 2);

    /// DownloadInstrument(this, pInstrument, ppDownloadedInstrument,
    /// pNoteRanges, dwNumNoteRanges): record the instrument on the port and
    /// hand back a downloaded-instrument token.
    #[allow(non_snake_case)]
    pub fn DownloadInstrument_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let inst = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let pp_downloaded = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let ret = port_download_instrument(ctx, this, inst, 0, pp_downloaded);
        log::debug!(
            "dmusic port DownloadInstrument inst={inst:#x} (ret={return_addr:#x}) = {ret:#x}"
        );
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(6 * 4);
        ctx.indirect(return_addr)
    }
    stub!(UnloadInstrument_stub, 2);
    stub_out!(GetLatencyClock_stub, 2, 1);
    stub_out!(GetRunningStats_stub, 2, 1);
    stub!(Compact_stub, 1);

    /// GetCaps(this, pPortCaps): report the same DMUS_PORTCAPS the
    /// enumerator does for the emulated port.
    #[allow(non_snake_case)]
    pub fn GetCaps_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let caps = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let ret = write_port_caps(ctx, caps);
        log::debug!("dmusic port GetCaps = {ret:#x} (ret={return_addr:#x})");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    stub!(DeviceIoControl_stub, 8);
    stub!(SetNumChannelGroups_stub, 2);
    stub_out!(GetNumChannelGroups_stub, 2, 1);
    stub!(Activate_stub, 2);
    stub!(SetChannelPriority_stub, 4);
    stub_out!(GetChannelPriority_stub, 4, 3);
    stub!(SetDirectSound_stub, 3);

    /// The emulated port's output format: PCM 22050 Hz stereo 16-bit,
    /// matching the rate of the game's `aud22` sample banks.
    const PORT_RATE: u32 = 22050;
    const PORT_FORMAT_SIZE: u32 = 18; // sizeof(WAVEFORMATEX)

    /// GetFormat(this, pWaveFormatEx, pdwWaveFormatExSize, pdwBufferSize):
    /// `pdwWaveFormatExSize` is in/out — the caller supplies the format
    /// buffer size (or queries it with a null `pWaveFormatEx`) and receives
    /// the required size; `pdwBufferSize` receives the suggested streaming
    /// buffer size in bytes (one second of output).
    #[allow(non_snake_case)]
    pub fn GetFormat_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let p_fmt = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let p_size = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let p_bufsize = ctx.memory.read::<u32>(esp.wrapping_add(16));
        let mut ret = S_OK;
        if p_size == 0 {
            ret = E_POINTER;
        } else {
            let in_size = crate::Ptr::<u32>::new(p_size)
                .read(&ctx.memory)
                .unwrap_or(0);
            if crate::Ptr::<u32>::new(p_size)
                .write(&mut ctx.memory, PORT_FORMAT_SIZE)
                .is_none()
            {
                ret = E_POINTER;
            } else if p_fmt != 0 {
                if in_size < PORT_FORMAT_SIZE
                    || !crate::ddraw::guest_range(ctx, p_fmt, PORT_FORMAT_SIZE)
                {
                    ret = E_INVALIDARG;
                } else {
                    ctx.memory.write(
                        p_fmt,
                        crate::dsound::WAVEFORMATEX {
                            wFormatTag: 1, // WAVE_FORMAT_PCM
                            nChannels: 2,
                            nSamplesPerSec: PORT_RATE,
                            nAvgBytesPerSec: PORT_RATE * 4,
                            nBlockAlign: 4,
                            wBitsPerSample: 16,
                            cbSize: 0,
                        },
                    );
                }
            }
        }
        if ret == S_OK
            && p_bufsize != 0
            && crate::Ptr::<u32>::new(p_bufsize)
                .write(&mut ctx.memory, PORT_RATE * 4)
                .is_none()
        {
            ret = E_POINTER;
        }
        log::debug!("dmusic port GetFormat (ret={return_addr:#x}) = {ret:#x}");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(5 * 4);
        ctx.indirect(return_addr)
    }

    vtable!(
        PORT_VTABLE,
        get_vtable,
        0xfafc_2000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            PlayBuffer_stub,
            SetReadNotificationHandle_stub,
            Read_stub,
            DownloadInstrument_stub,
            UnloadInstrument_stub,
            GetLatencyClock_stub,
            GetRunningStats_stub,
            Compact_stub,
            GetCaps_stub,
            DeviceIoControl_stub,
            SetNumChannelGroups_stub,
            GetNumChannelGroups_stub,
            Activate_stub,
            SetChannelPriority_stub,
            GetChannelPriority_stub,
            SetDirectSound_stub,
            GetFormat_stub,
        ]
    );
}

const DMUS_OBJECTDESC_CLASS_OFFSET: u32 = 24;

/// Fill a `DMUS_OBJECTDESC` with `class` when the caller has supplied a
/// valid descriptor pointer. The descriptor `dwSize` field at offset 0 is
/// left unchanged; `dwValidData` gets the `DMUS_OBJ_CLASS` flag and
/// `guidClass` is set to `class`.
fn fill_object_desc(ctx: &mut Context, p_desc: u32, class: GUID) -> u32 {
    if p_desc == 0 {
        return E_POINTER;
    }
    if !crate::ddraw::guest_range(ctx, p_desc, DMUS_OBJECTDESC_SIZE) {
        return E_POINTER;
    }
    let Some(size) = crate::Ptr::<u32>::new(p_desc).read(&ctx.memory) else {
        return E_POINTER;
    };
    if size < DMUS_OBJECTDESC_CLASS_OFFSET + 16 {
        return E_INVALIDARG;
    }
    let Some(valid) = crate::Ptr::<u32>::new(p_desc.saturating_add(4)).read(&ctx.memory) else {
        return E_POINTER;
    };
    if crate::Ptr::<u32>::new(p_desc.saturating_add(4))
        .write(&mut ctx.memory, valid | DMUS_OBJ_CLASS)
        .is_none()
    {
        return E_POINTER;
    }
    if crate::Ptr::<GUID>::new(p_desc.saturating_add(DMUS_OBJECTDESC_CLASS_OFFSET))
        .write(&mut ctx.memory, class)
        .is_none()
    {
        return E_POINTER;
    }
    S_OK
}

pub mod music_object {
    use super::*;

    #[allow(non_snake_case)]
    pub fn QueryInterface_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let riid = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let ppv = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let mut ret = S_OK;
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            ret = E_POINTER;
        } else if let Some(iid) = read_guid(ctx, riid) {
            if iid_matches(&iid, &[IID_IDirectMusicObject]) {
                if crate::Ptr::<u32>::new(ppv)
                    .write(&mut ctx.memory, this)
                    .is_none()
                {
                    ret = E_POINTER;
                } else {
                    add_ref_object(this);
                }
            } else if iid_matches(
                &iid,
                &[
                    IID_IDirectMusicSegment,
                    IID_IDirectMusicSegment2,
                    IID_IDirectMusicSegment8,
                ],
            ) {
                let doc = doc_of(ctx, this);
                ret = super::segment::create_for(ctx, riid, ppv, doc);
            } else if iid == IID_IDirectMusicCollection {
                let doc = doc_of(ctx, this);
                ret = super::collection::create_for(ctx, riid, ppv, doc);
            } else if iid == IID_IPersistStream || iid == IID_IPersist {
                let doc = doc_of(ctx, this);
                ret = super::persist_stream::create_for(ctx, riid, ppv, doc);
            } else {
                if crate::Ptr::<u32>::new(ppv)
                    .write(&mut ctx.memory, 0)
                    .is_none()
                {
                    ret = E_POINTER;
                } else {
                    ret = E_NOINTERFACE;
                }
            }
        } else {
            let _ = crate::Ptr::<u32>::new(ppv).write(&mut ctx.memory, 0);
            ret = E_POINTER;
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    /// GetDescriptor(this, pDesc): report that this object is a segment.
    #[allow(non_snake_case)]
    pub fn GetDescriptor_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let p_desc = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let ret = fill_object_desc(ctx, p_desc, CLSID_DirectMusicSegment);
        log::debug!("dmusic music_object GetDescriptor (ret={return_addr:#x}) = {ret:#x}");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    stub!(SetDescriptor_stub, 2);

    /// ParseDescriptor(this, pStream, pDesc): mark the descriptor as a segment.
    #[allow(non_snake_case)]
    pub fn ParseDescriptor_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let p_desc = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let ret = fill_object_desc(ctx, p_desc, CLSID_DirectMusicSegment);
        log::debug!("dmusic music_object ParseDescriptor (ret={return_addr:#x}) = {ret:#x}");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    vtable!(
        MUSIC_OBJECT_VTABLE,
        get_vtable,
        0xfafc_7000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            GetDescriptor_stub,
            SetDescriptor_stub,
            ParseDescriptor_stub,
        ]
    );

    pub fn create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return E_POINTER;
        }
        let ppv_out = crate::Ptr::<u32>::new(ppv);
        let Some(iid) = read_guid(ctx, riid) else {
            if ppv_out.write(&mut ctx.memory, 0).is_none() {
                return E_POINTER;
            }
            return E_NOINTERFACE;
        };
        if iid_matches(&iid, &[IID_IDirectMusicObject]) {
            create_doc(ctx, riid, ppv, &[IID_IDirectMusicObject], get_vtable, 0)
        } else if iid_matches(
            &iid,
            &[
                IID_IDirectMusicSegment,
                IID_IDirectMusicSegment2,
                IID_IDirectMusicSegment8,
            ],
        ) {
            super::segment::create(ctx, riid, ppv)
        } else if iid == IID_IPersistStream {
            super::persist_stream::create(ctx, riid, ppv)
        } else if ppv_out.write(&mut ctx.memory, 0).is_none() {
            E_POINTER
        } else {
            E_NOINTERFACE
        }
    }

    /// `create` for a sibling interface on an existing object: the new
    /// object shares `doc`'s loaded data.
    pub fn create_for(ctx: &mut Context, riid: u32, ppv: u32, doc: u32) -> u32 {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return E_POINTER;
        }
        let ppv_out = crate::Ptr::<u32>::new(ppv);
        let Some(iid) = read_guid(ctx, riid) else {
            if ppv_out.write(&mut ctx.memory, 0).is_none() {
                return E_POINTER;
            }
            return E_NOINTERFACE;
        };
        if iid_matches(&iid, &[IID_IDirectMusicObject]) {
            create_doc(ctx, riid, ppv, &[IID_IDirectMusicObject], get_vtable, doc)
        } else {
            create(ctx, riid, ppv)
        }
    }
}

pub mod persist_stream {
    use super::*;

    /// GetClassID(this, pClassID): report the segment class.
    #[allow(non_snake_case)]
    pub fn GetClassID_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let p_classid = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let mut ret = S_OK;
        if !crate::ddraw::guest_range(ctx, p_classid, 16)
            || crate::Ptr::<GUID>::new(p_classid)
                .write(&mut ctx.memory, CLSID_DirectMusicSegment)
                .is_none()
        {
            ret = E_POINTER;
        }
        log::debug!("dmusic persist_stream GetClassID (ret={return_addr:#x}) = {ret:#x}");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    /// IsDirty(this): not dirty.
    #[allow(non_snake_case)]
    pub fn IsDirty_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        log::debug!("dmusic persist_stream IsDirty (ret={return_addr:#x}) = S_FALSE");
        ctx.cpu.regs.eax = S_FALSE;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(2 * 4);
        ctx.indirect(return_addr)
    }

    /// Load(this, pStm): consume the object's RIFF chunk from the stream
    /// and store the parsed document under the doc key the sibling
    /// interfaces share.
    #[allow(non_snake_case)]
    pub fn Load_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let pstm = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let data = read_stream_chunk(ctx, pstm);
        if !data.is_empty() {
            let doc = parse_doc(&data);
            log::debug!(
                "dmusic doc loaded: tracks={} instruments={} parts={} patterns={} tempo={}",
                doc.tracks.len(),
                doc.instruments.len(),
                doc.parts.len(),
                doc.patterns.len(),
                doc.tempo
            );
            docs().insert(doc_of(ctx, this), doc);
        }
        log::debug!(
            "dmusic persist_stream Load pstm={pstm:#x} bytes={} (ret={return_addr:#x}) = S_OK",
            data.len()
        );
        ctx.cpu.regs.eax = S_OK;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    /// Save(this, pStm, fClearDirty): no-op.
    #[allow(non_snake_case)]
    pub fn Save_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        log::debug!("dmusic persist_stream Save (ret={return_addr:#x}) = S_OK");
        ctx.cpu.regs.eax = S_OK;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    /// GetSizeMax(this, pcbSize): the loaded chunk's byte size (0 unloaded).
    #[allow(non_snake_case)]
    pub fn GetSizeMax_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let pcb_size = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let mut ret = S_OK;
        let size = docs()
            .get(&doc_of(ctx, this))
            .map(|d| d.data.len() as u32)
            .unwrap_or(0);
        if pcb_size != 0
            && (!crate::ddraw::guest_range(ctx, pcb_size, 8)
                || crate::Ptr::<u32>::new(pcb_size)
                    .write(&mut ctx.memory, size)
                    .is_none()
                || crate::Ptr::<u32>::new(pcb_size.wrapping_add(4))
                    .write(&mut ctx.memory, 0)
                    .is_none())
        {
            ret = E_POINTER;
        }
        log::debug!("dmusic persist_stream GetSizeMax (ret={return_addr:#x}) = {ret:#x}");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    #[allow(non_snake_case)]
    pub fn QueryInterface_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let riid = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let ppv = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let mut ret = S_OK;
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            ret = E_POINTER;
        } else if let Some(iid) = read_guid(ctx, riid) {
            if iid == IID_IPersistStream
                || iid == IID_IPersist
                || iid_matches(&iid, &[IID_IUnknown])
            {
                if crate::Ptr::<u32>::new(ppv)
                    .write(&mut ctx.memory, this)
                    .is_none()
                {
                    ret = E_POINTER;
                } else {
                    add_ref_object(this);
                }
            } else if iid_matches(
                &iid,
                &[
                    IID_IDirectMusicSegment,
                    IID_IDirectMusicSegment2,
                    IID_IDirectMusicSegment8,
                ],
            ) {
                let doc = doc_of(ctx, this);
                ret = super::segment::create_for(ctx, riid, ppv, doc);
            } else if iid == IID_IDirectMusicCollection {
                let doc = doc_of(ctx, this);
                ret = super::collection::create_for(ctx, riid, ppv, doc);
            } else if iid == IID_IDirectMusicObject {
                let doc = doc_of(ctx, this);
                ret = super::music_object::create_for(ctx, riid, ppv, doc);
            } else {
                if crate::Ptr::<u32>::new(ppv)
                    .write(&mut ctx.memory, 0)
                    .is_none()
                {
                    ret = E_POINTER;
                } else {
                    ret = E_NOINTERFACE;
                }
            }
        } else {
            let _ = crate::Ptr::<u32>::new(ppv).write(&mut ctx.memory, 0);
            ret = E_POINTER;
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    vtable!(
        PERSIST_STREAM_VTABLE,
        get_vtable,
        0xfafc_8000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            GetClassID_stub,
            IsDirty_stub,
            Load_stub,
            Save_stub,
            GetSizeMax_stub,
        ]
    );

    pub fn create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
        create_for(ctx, riid, ppv, 0)
    }

    /// `create` for a sibling interface on an existing object: the new
    /// object shares `doc`'s loaded data.
    pub fn create_for(ctx: &mut Context, riid: u32, ppv: u32, doc: u32) -> u32 {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return E_POINTER;
        }
        let ppv_out = crate::Ptr::<u32>::new(ppv);
        let Some(iid) = read_guid(ctx, riid) else {
            if ppv_out.write(&mut ctx.memory, 0).is_none() {
                return E_POINTER;
            }
            return E_NOINTERFACE;
        };
        if iid == IID_IPersistStream || iid == IID_IPersist || iid_matches(&iid, &[IID_IUnknown]) {
            create_doc(ctx, riid, ppv, &[IID_IPersistStream], get_vtable, doc)
        } else if iid_matches(
            &iid,
            &[
                IID_IDirectMusicSegment,
                IID_IDirectMusicSegment2,
                IID_IDirectMusicSegment8,
            ],
        ) {
            super::segment::create_for(ctx, riid, ppv, doc)
        } else if iid == IID_IDirectMusicCollection {
            super::collection::create_for(ctx, riid, ppv, doc)
        } else if iid == IID_IDirectMusicObject {
            super::music_object::create_for(ctx, riid, ppv, doc)
        } else if ppv_out.write(&mut ctx.memory, 0).is_none() {
            E_POINTER
        } else {
            E_NOINTERFACE
        }
    }
}

pub mod segment {
    use super::*;

    /// QueryInterface(this, riid, ppv): segment interfaces return `this`;
    /// `IID_IDirectMusicObject` is delegated to a fresh music-object stub so
    /// callers can use the object for parsing/loading metadata.
    #[allow(non_snake_case)]
    pub fn QueryInterface_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let riid = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let ppv = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let mut ret = S_OK;
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            ret = E_POINTER;
        } else if let Some(iid) = read_guid(ctx, riid) {
            if iid_matches(
                &iid,
                &[
                    IID_IDirectMusicSegment,
                    IID_IDirectMusicSegment2,
                    IID_IDirectMusicSegment8,
                ],
            ) {
                if crate::Ptr::<u32>::new(ppv)
                    .write(&mut ctx.memory, this)
                    .is_none()
                {
                    ret = E_POINTER;
                } else {
                    add_ref_object(this);
                }
            } else if iid == IID_IDirectMusicObject {
                let doc = doc_of(ctx, this);
                ret = super::music_object::create_for(ctx, riid, ppv, doc);
            } else if iid == IID_IDirectMusicCollection {
                let doc = doc_of(ctx, this);
                ret = super::collection::create_for(ctx, riid, ppv, doc);
            } else if iid == IID_IPersistStream || iid == IID_IPersist {
                let doc = doc_of(ctx, this);
                ret = super::persist_stream::create_for(ctx, riid, ppv, doc);
            } else {
                if crate::Ptr::<u32>::new(ppv)
                    .write(&mut ctx.memory, 0)
                    .is_none()
                {
                    ret = E_POINTER;
                } else {
                    ret = E_NOINTERFACE;
                }
            }
        } else {
            let _ = crate::Ptr::<u32>::new(ppv).write(&mut ctx.memory, 0);
            ret = E_POINTER;
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    /// GetLength(this, pmtLength): the loaded segment's `segh` length in
    /// music ticks (0 until a document is loaded).
    #[allow(non_snake_case)]
    pub fn GetLength_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let out = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let mut ret = S_OK;
        let doc = doc_of(ctx, this);
        let length = docs().get(&doc).map(|d| d.length).unwrap_or(0);
        if out != 0
            && crate::Ptr::<u32>::new(out)
                .write(&mut ctx.memory, length)
                .is_none()
        {
            ret = E_POINTER;
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    stub!(SetLength_stub, 2);

    /// GetRepeats(this, pdwRepeats): the loaded segment's `segh` repeat
    /// count (0 until a document is loaded).
    #[allow(non_snake_case)]
    pub fn GetRepeats_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let out = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let mut ret = S_OK;
        let repeats = docs()
            .get(&doc_of(ctx, this))
            .map(|d| d.repeats)
            .unwrap_or(0);
        if out != 0
            && crate::Ptr::<u32>::new(out)
                .write(&mut ctx.memory, repeats)
                .is_none()
        {
            ret = E_POINTER;
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    /// SetRepeats(this, dwRepeats): record the repeat count on the segment
    /// object — motif segments share a doc, so it can't live on `Doc`.
    #[allow(non_snake_case)]
    pub fn SetRepeats_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let repeats = ctx.memory.read::<u32>(esp.wrapping_add(8));
        SEG_REPEATS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(this, repeats);
        log::debug!("dmusic segment SetRepeats this={this:#x} repeats={repeats:#x}");
        ctx.cpu.regs.eax = S_OK;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }
    stub_out!(GetDefaultResolution_stub, 2, 1, S_OK, u32);
    stub!(SetDefaultResolution_stub, 2);

    /// GetTrack(this, rguidType, dwGroupBits, dwIndex, ppTrack): enumerate
    /// the loaded segment's tracks, filtered by class GUID and group bits,
    /// returning the `dwIndex`-th match.
    #[allow(non_snake_case)]
    pub fn GetTrack_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let rguid = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let group_bits = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let index = ctx.memory.read::<u32>(esp.wrapping_add(16));
        let ppv = ctx.memory.read::<u32>(esp.wrapping_add(20));
        let mut ret = S_OK;
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            ret = E_POINTER;
        } else {
            let doc = doc_of(ctx, this);
            let want = read_guid(ctx, rguid);
            let found = {
                let docs = docs();
                docs.get(&doc).and_then(|d| {
                    let mut seen = 0u32;
                    d.tracks.iter().enumerate().find_map(|(i, t)| {
                        let class_ok =
                            want.is_none_or(|w| w == t.clsid || w == GUID_DirectMusicAllTypes);
                        if class_ok && t.group & group_bits != 0 {
                            let hit = seen == index;
                            seen += 1;
                            hit.then_some(i)
                        } else {
                            None
                        }
                    })
                })
            };
            match found {
                Some(i) => match super::track::create(ctx, doc, i as u32) {
                    Some(track) => {
                        if crate::Ptr::<u32>::new(ppv)
                            .write(&mut ctx.memory, track)
                            .is_none()
                        {
                            ret = E_POINTER;
                        }
                    }
                    None => ret = E_OUTOFMEMORY,
                },
                None => {
                    let _ = crate::Ptr::<u32>::new(ppv).write(&mut ctx.memory, 0);
                    ret = DMUS_E_NOT_FOUND;
                }
            }
        }
        let out_track = if crate::ddraw::guest_range(ctx, ppv, 4) {
            ctx.memory.read::<u32>(ppv)
        } else {
            0
        };
        log::debug!(
            "dmusic GetTrack idx={index} this={this:#x} -> {out_track:#x} (ret={return_addr:#x}) = {ret:#x}"
        );
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(6 * 4);
        ctx.indirect(return_addr)
    }

    stub_out!(GetTrackGroup_stub, 3, 2, S_OK, u32);
    stub!(InsertTrack_stub, 3);
    stub!(RemoveTrack_stub, 2);
    stub_out!(InitPlay_stub, 4, 1, S_OK, u32);
    stub_out!(GetGraph_stub, 2, 1, S_OK, u32);
    stub!(SetGraph_stub, 2);
    stub!(AddNotificationType_stub, 2);
    stub!(RemoveNotificationType_stub, 2);

    /// GetParam(this, rguidType, dwGroupBits, dwIndex, mtTime, pmtNext, pParam):
    /// zero `pmtNext` if provided; leave `pParam` untouched because its size is
    /// determined by the parameter type.
    #[allow(non_snake_case)]
    pub fn GetParam_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let pmt_next = ctx.memory.read::<u32>(esp.wrapping_add(6 * 4));
        let mut ret = S_OK;
        if pmt_next != 0
            && crate::Ptr::<u32>::new(pmt_next)
                .write(&mut ctx.memory, 0)
                .is_none()
        {
            ret = E_POINTER;
        }
        log::debug!("dmusic GetParam (ret={return_addr:#x})");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(8 * 4);
        ctx.indirect(return_addr)
    }

    stub!(SetParam_stub, 6);
    stub_out!(Clone_stub, 4, 3, S_OK, u32);
    stub!(SetStartPoint_stub, 2);
    stub_out!(GetStartPoint_stub, 2, 1, S_OK, u32);
    stub!(SetLoopPoints_stub, 3);

    /// GetLoopPoints(this, pmtStart, pmtEnd): zero both out parameters.
    #[allow(non_snake_case)]
    pub fn GetLoopPoints_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let pmt_start = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let pmt_end = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let mut ret = S_OK;
        for out in [pmt_start, pmt_end] {
            if out != 0
                && crate::Ptr::<u32>::new(out)
                    .write(&mut ctx.memory, 0)
                    .is_none()
            {
                ret = E_POINTER;
            }
        }
        log::debug!("dmusic GetLoopPoints (ret={return_addr:#x})");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    stub!(SetPChannelsUsed_stub, 3);
    stub!(SetTrackConfig_stub, 6);
    stub_out!(GetAudioPathConfig_stub, 2, 1, S_OK, u32);
    stub_out!(Compose_stub, 5, 4, S_OK, u32);
    stub!(Download_stub, 2);
    stub!(Unload_stub, 2);

    vtable!(
        SEGMENT_VTABLE,
        get_vtable,
        0xfafc_5000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            GetLength_stub,
            SetLength_stub,
            GetRepeats_stub,
            SetRepeats_stub,
            GetDefaultResolution_stub,
            SetDefaultResolution_stub,
            GetTrack_stub,
            GetTrackGroup_stub,
            InsertTrack_stub,
            RemoveTrack_stub,
            InitPlay_stub,
            GetGraph_stub,
            SetGraph_stub,
            AddNotificationType_stub,
            RemoveNotificationType_stub,
            GetParam_stub,
            SetParam_stub,
            Clone_stub,
            SetStartPoint_stub,
            GetStartPoint_stub,
            SetLoopPoints_stub,
            GetLoopPoints_stub,
            SetPChannelsUsed_stub,
            SetTrackConfig_stub,
            GetAudioPathConfig_stub,
            Compose_stub,
            Download_stub,
            Unload_stub,
        ]
    );

    pub fn create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return E_POINTER;
        }
        let ppv_out = crate::Ptr::<u32>::new(ppv);
        let Some(iid) = read_guid(ctx, riid) else {
            if ppv_out.write(&mut ctx.memory, 0).is_none() {
                return E_POINTER;
            }
            return E_NOINTERFACE;
        };
        if iid_matches(
            &iid,
            &[
                IID_IDirectMusicSegment,
                IID_IDirectMusicSegment2,
                IID_IDirectMusicSegment8,
            ],
        ) {
            create_doc(
                ctx,
                riid,
                ppv,
                &[
                    IID_IDirectMusicSegment,
                    IID_IDirectMusicSegment2,
                    IID_IDirectMusicSegment8,
                ],
                get_vtable,
                0,
            )
        } else if iid == IID_IDirectMusicObject {
            super::music_object::create(ctx, riid, ppv)
        } else if iid == IID_IPersistStream || iid == IID_IPersist {
            super::persist_stream::create(ctx, riid, ppv)
        } else if ppv_out.write(&mut ctx.memory, 0).is_none() {
            E_POINTER
        } else {
            E_NOINTERFACE
        }
    }

    /// `create` for a sibling interface on an existing object: the new
    /// object shares `doc`'s loaded data.
    pub fn create_for(ctx: &mut Context, riid: u32, ppv: u32, doc: u32) -> u32 {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return E_POINTER;
        }
        let ppv_out = crate::Ptr::<u32>::new(ppv);
        let Some(iid) = read_guid(ctx, riid) else {
            if ppv_out.write(&mut ctx.memory, 0).is_none() {
                return E_POINTER;
            }
            return E_NOINTERFACE;
        };
        if iid_matches(
            &iid,
            &[
                IID_IDirectMusicSegment,
                IID_IDirectMusicSegment2,
                IID_IDirectMusicSegment8,
            ],
        ) {
            create_doc(
                ctx,
                riid,
                ppv,
                &[
                    IID_IDirectMusicSegment,
                    IID_IDirectMusicSegment2,
                    IID_IDirectMusicSegment8,
                ],
                get_vtable,
                doc,
            )
        } else {
            create(ctx, riid, ppv)
        }
    }

    /// Allocate a segment for a caller that produces one directly (a band's
    /// `CreateSegment`, a style's `GetMotif`) rather than through
    /// `QueryInterface`.
    pub fn create_direct(ctx: &mut Context, ppv: u32) -> u32 {
        super::alloc_doc_to(ctx, ppv, get_vtable, 0)
    }
}

/// `IDirectMusicSegmentState`: the object `PlaySegment` returns for tracking
/// and stopping a running segment. It shares the segment's document so
/// `IsPlaying`/`Stop` resolve to the same playing entry.
pub mod segstate {
    use super::*;

    query_interface!(
        QueryInterface_stub,
        &[IID_IDirectMusicSegmentState, IID_IDirectMusicSegmentState8,]
    );

    // GetSegment(this, ppSegment): the segment this state is playing — the
    // state's `doc` field is the segment doc, which is the segment object
    // itself for loaded segments.
    stub_out!(GetSegment_stub, 2, 1);
    stub_out!(GetStartTime_stub, 2, 1, S_OK, u64);
    stub_out!(GetSeek_stub, 2, 1);
    stub_out!(GetStartPoint_stub, 2, 1);

    /// Allocate a segment-state object sharing `doc` (the playing segment's
    /// document).
    pub fn create(ctx: &mut Context, ppv: u32, doc: u32) -> u32 {
        super::alloc_doc_to(ctx, ppv, get_vtable, doc)
    }

    vtable!(
        SEGSTATE_VTABLE,
        get_vtable,
        0xfafc_6000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            GetSegment_stub,
            GetStartTime_stub,
            GetSeek_stub,
            GetStartPoint_stub,
        ]
    );
}

pub mod track {
    use super::*;

    query_interface!(
        QueryInterface_stub,
        &[IID_IDirectMusicTrack, IID_IDirectMusicTrack8]
    );

    // Init(this, pSegment, pSegmentState, pDescriptor): accept the init.
    stub!(Init_stub, 4);
    // InitPlay(this, pSegmentState, pPerformance, ppStateData, dwVirtualTrackID, dwFlags).
    stub!(InitPlay_stub, 6);
    // EndPlay(this, pStateData).
    stub!(EndPlay_stub, 2);
    // Play(this, pStateData, mtStart, mtEnd, mtOffset, dwFlags, pPerformance,
    // pSegmentState, dwVirtualID) — no synthesis path yet.
    stub!(Play_stub, 9);

    /// GetParam(this, rguidType, mtTime, pmtNext, pParam): zero `pmtNext`
    /// when supplied and report the param as unsupported.
    #[allow(non_snake_case)]
    pub fn GetParam_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let pmt_next = ctx.memory.read::<u32>(esp.wrapping_add(4 * 4));
        if pmt_next != 0 {
            let _ = crate::Ptr::<u32>::new(pmt_next).write(&mut ctx.memory, 0);
        }
        ctx.cpu.regs.eax = DMUS_E_GET_UNSUPPORTED;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(6 * 4);
        ctx.indirect(return_addr)
    }

    /// Locate the embedded `RIFF DMBD` band chunk inside this track's
    /// `RIFF DMTK` body (`DocTrack::data_off`/`data_len`). Band tracks wrap
    /// the band document in `DMBT`/`lbdl`/`lbnd` containers, so scan the
    /// whole range for a `RIFF`-form-`DMBD` signature.
    fn track_dmbd(data: &[u8], off: usize, len: usize) -> Option<&[u8]> {
        let end = (off + len).min(data.len());
        let mut i = off;
        while i + 12 <= end {
            if &data[i..i + 4] == b"RIFF" && &data[i + 8..i + 12] == b"DMBD" {
                let size = u32::from_le_bytes(data[i + 4..i + 8].try_into().unwrap()) as usize;
                let chunk_end = (i + 8 + size).min(data.len());
                return Some(&data[i..chunk_end]);
            }
            i += 1;
        }
        None
    }

    /// SetParam(this, rguidType, dwGroupBits, pParam): `GUID_Download` on a
    /// band track parses the embedded `RIFF DMBD`'s instrument list and
    /// downloads each onto the performance `pParam` carries (the same work
    /// `band::Download` does for a standalone `.bnd`). Other params are
    /// accepted silently.
    #[allow(non_snake_case)]
    pub fn SetParam_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let rguid = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let perf = ctx.memory.read::<u32>(esp.wrapping_add(16));
        let doc = ctx.memory.read::<u32>(this.wrapping_add(4));
        let idx = ctx.memory.read::<u32>(this.wrapping_add(8));
        let instruments = if read_guid(ctx, rguid) == Some(GUID_Download) {
            docs()
                .get(&doc)
                .and_then(|d| {
                    d.tracks.get(idx as usize).and_then(|t| {
                        track_dmbd(&d.data, t.data_off, t.data_len)
                            .map(super::band::dmbd_instruments)
                    })
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if !instruments.is_empty() {
            super::download_instruments(ctx, perf, &instruments);
        }
        log::debug!(
            "dmusic track SetParam this={this:#x} band_instruments={} (ret={return_addr:#x})",
            instruments.len()
        );
        ctx.cpu.regs.eax = S_OK;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(5 * 4);
        ctx.indirect(return_addr)
    }

    /// IsParamSupported(this, rguidType): `GUID_Download`/`GUID_Unload` are
    /// the ones the game asks band tracks about.
    #[allow(non_snake_case)]
    pub fn IsParamSupported_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let rguid = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let ret = match read_guid(ctx, rguid) {
            Some(g) if g == GUID_Download || g == GUID_Unload => S_OK,
            Some(_) => S_FALSE,
            None => E_POINTER,
        };
        log::debug!("dmusic track IsParamSupported (ret={return_addr:#x}) = {ret:#x}");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    stub!(AddNotificationType_stub, 2);
    stub!(RemoveNotificationType_stub, 2);

    // Clone(this, mtStart, mtEnd, ppTrack): no real sub-range yet.
    stub_out!(Clone_stub, 4, 3, S_OK, u32);

    vtable!(
        TRACK_VTABLE,
        get_vtable,
        0xfafc_6000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            Init_stub,
            InitPlay_stub,
            EndPlay_stub,
            Play_stub,
            GetParam_stub,
            SetParam_stub,
            IsParamSupported_stub,
            AddNotificationType_stub,
            RemoveNotificationType_stub,
            Clone_stub,
        ]
    );

    /// Allocate a track object `{vtable, doc, track_index}` for `GetTrack`.
    pub fn create(ctx: &mut Context, doc: u32, track_index: u32) -> Option<u32> {
        let vtable = get_vtable(ctx);
        if vtable == 0 {
            return None;
        }
        let kernel32 = kernel32::lock();
        let addr = kernel32.process_heap.try_alloc(&mut ctx.memory, 12)?;
        drop(kernel32);
        ctx.memory.write(addr, vtable);
        ctx.memory.write::<u32>(addr + 4, doc);
        ctx.memory.write::<u32>(addr + 8, track_index);
        log::debug!("dmusic track::create {addr:#x} vt={vtable:#x} doc={doc:#x} idx={track_index}");
        register_object(addr);
        Some(addr)
    }
}

pub mod loader {
    use super::*;

    query_interface!(QueryInterface_stub, &[IID_IDirectMusicLoader]);

    /// Read a caller-supplied `DMUS_OBJECTDESC`: `(valid bits, guidObject,
    /// guidClass, wszFileName)`. Fields are only meaningful when
    /// `dwValidData` marks them; `wszFileName` is a 260-unit UTF-16 string
    /// at +312.
    fn read_object_desc(
        ctx: &Context,
        p_desc: u32,
    ) -> (u32, Option<GUID>, Option<GUID>, Option<String>) {
        if !crate::ddraw::guest_range(ctx, p_desc, DMUS_OBJECTDESC_SIZE) {
            return (0, None, None, None);
        }
        let valid = crate::Ptr::<u32>::new(p_desc.wrapping_add(4))
            .read(&ctx.memory)
            .unwrap_or(0);
        let object = if valid & DMUS_OBJ_OBJECT != 0 {
            crate::Ptr::<GUID>::new(p_desc.wrapping_add(8)).read(&ctx.memory)
        } else {
            None
        };
        let class = if valid & DMUS_OBJ_CLASS != 0 {
            crate::Ptr::<GUID>::new(p_desc.wrapping_add(DMUS_OBJECTDESC_CLASS_OFFSET))
                .read(&ctx.memory)
        } else {
            None
        };
        let file = if valid & DMUS_OBJ_FILENAME != 0
            && crate::ddraw::guest_range(
                ctx,
                p_desc.wrapping_add(DMUS_OBJECTDESC_FILENAME),
                DMUS_OBJECTDESC_FILENAME_LEN * 2,
            ) {
            let mut units = Vec::new();
            for i in 0..DMUS_OBJECTDESC_FILENAME_LEN {
                let unit =
                    crate::Ptr::<u16>::new(p_desc.wrapping_add(DMUS_OBJECTDESC_FILENAME + i * 2))
                        .read(&ctx.memory);
                match unit {
                    Some(0) | None => break,
                    Some(u) => units.push(u),
                }
            }
            (!units.is_empty()).then(|| String::from_utf16_lossy(&units))
        } else {
            None
        };
        (valid, object, class, file)
    }

    /// Resolve a content file the descriptor names: the plain filesystem view
    /// `kernel32` file calls get first, then the game's packed archives.
    pub(crate) fn resolve_content_file(name: &str) -> Option<Vec<u8>> {
        let resolved = crate::kernel32::file::resolve_path(name);
        if let Ok(data) = host::fs::read(&resolved) {
            return Some(data);
        }
        let data = crate::ar::member(name);
        if data.is_none() {
            log::debug!("dmusic loader could not resolve file {name:?}");
        }
        data
    }

    /// GetObject(this, pDesc, riid, ppv): build an object for the requested
    /// interface, honoring the descriptor's `guidClass` and loading
    /// `wszFileName` content (filesystem first, then the `mm2aud.ar`-style
    /// archives) so collection/band requests get real data.
    #[allow(non_snake_case)]
    pub fn GetObject_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let p_desc = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let riid = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let ppv = ctx.memory.read::<u32>(esp.wrapping_add(16));
        let iid = read_guid(ctx, riid);
        let (valid, object, class, file) = read_object_desc(ctx, p_desc);
        log::debug!(
            "dmusic loader GetObject p_desc={p_desc:#x} valid={valid:#x} object={object:?} class={class:?} file={file:?} iid={iid:?} ppv={ppv:#x}"
        );
        let Some(iid) = iid else {
            let _ = crate::Ptr::<u32>::new(ppv).write(&mut ctx.memory, 0);
            ctx.cpu.regs.eax = E_NOINTERFACE;
            ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(5 * 4);
            return ctx.indirect(return_addr);
        };
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            ctx.cpu.regs.eax = E_POINTER;
            ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(5 * 4);
            return ctx.indirect(return_addr);
        }
        let data = file.as_deref().and_then(resolve_content_file);
        let class = class.unwrap_or(CLSID_DirectMusicSegment);
        let ret = if iid == IID_IDirectMusicObject || iid == IID_IUnknown {
            dmusic_obj::create(ctx, riid, ppv, class)
        } else if iid == IID_IPersistStream || iid == IID_IPersist {
            persist_stream::create(ctx, riid, ppv)
        } else if iid_matches(
            &iid,
            &[
                IID_IDirectMusicSegment,
                IID_IDirectMusicSegment2,
                IID_IDirectMusicSegment8,
            ],
        ) {
            segment::create(ctx, riid, ppv)
        } else if iid == IID_IDirectMusicCollection {
            collection::create(ctx, riid, ppv)
        } else if iid == IID_IDirectMusicBand {
            band::create(ctx, riid, ppv)
        } else if iid == IID_IDirectMusicStyle {
            style::create(ctx, riid, ppv)
        } else if iid == IID_IDirectMusicChordMap {
            chordmap::create(ctx, riid, ppv)
        } else {
            let _ = crate::Ptr::<u32>::new(ppv).write(&mut ctx.memory, 0);
            E_NOINTERFACE
        };
        // Attach the loaded bytes to the fresh object's document key so
        // every sibling interface shares them.
        if ret == S_OK
            && let Some(data) = data
            && let Some(obj) = crate::Ptr::<u32>::new(ppv).read(&ctx.memory)
            && obj != 0
        {
            docs().insert(obj, parse_doc(&data));
        }
        log::debug!("dmusic loader GetObject (ret={return_addr:#x}) = {ret:#x}");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(5 * 4);
        ctx.indirect(return_addr)
    }

    stub!(SetObject_stub, 2);
    stub!(SetSearchDirectory_stub, 4);
    /// ScanDirectory(this, rguidClass, pwzSearchPath, pwzFileExtension) walks
    /// a directory and adds matching objects to the loader cache. The emulated
    /// loader has no real filesystem search, so return `S_FALSE` (success but
    /// nothing found) instead of a misleading `S_OK`.
    #[allow(non_snake_case)]
    pub fn ScanDirectory_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        log::debug!("dmusic loader ScanDirectory (ret={return_addr:#x}) = S_FALSE");
        ctx.cpu.regs.eax = S_FALSE;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(5 * 4);
        ctx.indirect(return_addr)
    }
    stub!(CacheObject_stub, 2);
    stub!(ReleaseObject_stub, 2);
    stub!(ClearCache_stub, 2);
    stub!(EnableCache_stub, 3);

    /// EnumObject(this, pClassFilter, pCallback, pData) enumerates objects
    /// matching a class filter by calling the supplied callback. The emulated
    /// loader has no real content database, so return `S_FALSE` (success, zero
    /// objects) without calling the callback or touching the callback context.
    #[allow(non_snake_case)]
    pub fn EnumObject_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        log::debug!("dmusic loader EnumObject (ret={return_addr:#x}) = S_FALSE");
        ctx.cpu.regs.eax = S_FALSE;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(5 * 4);
        ctx.indirect(return_addr)
    }

    // IDirectMusicLoader8 additions.
    stub!(CollectGarbage_stub, 1);
    stub!(ReleaseObjectByUnknown_stub, 2);
    stub_out!(LoadObjectFromFile_stub, 5, 4, E_FAIL);

    vtable!(
        LOADER_VTABLE,
        get_vtable,
        0xfafc_3000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            GetObject_stub,
            SetObject_stub,
            SetSearchDirectory_stub,
            ScanDirectory_stub,
            CacheObject_stub,
            ReleaseObject_stub,
            ClearCache_stub,
            EnableCache_stub,
            EnumObject_stub,
            CollectGarbage_stub,
            ReleaseObjectByUnknown_stub,
            LoadObjectFromFile_stub,
        ]
    );

    pub fn create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
        super::create(ctx, riid, ppv, &[IID_IDirectMusicLoader], get_vtable)
    }
}

pub mod composer {
    use super::*;

    query_interface!(QueryInterface_stub, &[IID_IDirectMusicComposer]);

    // Every composition method needs a real composition engine, so they
    // fail explicitly after honoring the out-pointer contract.
    stub_out!(ComposeSegmentFromTemplate_stub, 6, 5, E_FAIL);
    stub_out!(ComposeSegmentFromShape_stub, 9, 8, E_FAIL);
    stub_out!(ComposeTransition_stub, 9, 8, E_FAIL);

    /// AutoTransition(this, pPerformance, pToSeg, wCommand, dwFlags,
    /// pChordMap, ppTransSeg, ppTransPerf, ppToPerf): zero all three out
    /// pointers, then fail.
    #[allow(non_snake_case)]
    pub fn AutoTransition_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let mut ret = E_FAIL;
        for k in 6..=8 {
            let out = ctx.memory.read::<u32>(esp.wrapping_add((k + 1) * 4));
            if out != 0
                && crate::Ptr::<u32>::new(out)
                    .write(&mut ctx.memory, 0)
                    .is_none()
            {
                ret = E_POINTER;
            }
        }
        log::debug!("dmusic AutoTransition (ret={return_addr:#x})");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(10 * 4);
        ctx.indirect(return_addr)
    }

    stub_out!(ComposeTemplateFromShape_stub, 7, 6, E_FAIL);
    stub!(ChangeChordMap_stub, 4, E_FAIL);

    vtable!(
        COMPOSER_VTABLE,
        get_vtable,
        0xfafc_4000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            ComposeSegmentFromTemplate_stub,
            ComposeSegmentFromShape_stub,
            ComposeTransition_stub,
            AutoTransition_stub,
            ComposeTemplateFromShape_stub,
            ChangeChordMap_stub,
        ]
    );

    pub fn create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
        super::create(ctx, riid, ppv, &[IID_IDirectMusicComposer], get_vtable)
    }
}

/// A DirectMusic content object the game instantiates by class — the Style,
/// Band, ChordMap and other `aud/dmusic` types it creates through
/// `CoCreateInstance`. The primary vtable is `IDirectMusicObject`, which
/// reports the class the object was created for so the descriptor the game
/// reads back matches what it asked for; `IPersistStream` and the class
/// interface are produced through `QueryInterface`.
pub mod dmusic_obj {
    use super::*;

    /// Object body: a vtable pointer, then the 16-byte class GUID at +4.
    const BODY: u32 = 4 + 16;
    const CLASS_OFF: u32 = 4;

    fn new(ctx: &mut Context, class: GUID) -> Option<u32> {
        let vtable = get_vtable(ctx);
        if vtable == 0 {
            return None;
        }
        let kernel32 = kernel32::lock();
        let addr = kernel32.process_heap.try_alloc(&mut ctx.memory, BODY)?;
        drop(kernel32);
        ctx.memory.write::<u32>(addr, vtable);
        ctx.memory.write::<GUID>(addr + CLASS_OFF, class);
        register_object(addr);
        Some(addr)
    }

    /// GetDescriptor(this, pDesc): report the class this object was created for.
    #[allow(non_snake_case)]
    pub fn GetDescriptor_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let p_desc = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let ret = match crate::Ptr::<GUID>::new(this.wrapping_add(CLASS_OFF)).read(&ctx.memory) {
            Some(class) => fill_object_desc(ctx, p_desc, class),
            None => E_POINTER,
        };
        log::debug!("dmusic obj GetDescriptor (ret={return_addr:#x}) = {ret:#x}");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    stub!(SetDescriptor_stub, 2);

    /// ParseDescriptor(this, pStream, pDesc): mark the descriptor with the
    /// object's class, like `music_object::ParseDescriptor`.
    #[allow(non_snake_case)]
    pub fn ParseDescriptor_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let p_desc = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let ret = match crate::Ptr::<GUID>::new(this.wrapping_add(CLASS_OFF)).read(&ctx.memory) {
            Some(class) => fill_object_desc(ctx, p_desc, class),
            None => E_POINTER,
        };
        log::debug!("dmusic obj ParseDescriptor (ret={return_addr:#x}) = {ret:#x}");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    /// QueryInterface(this, riid, ppv): the `IDirectMusicObject` view returns
    /// `this`; `IPersistStream` and the matching class interface delegate to a
    /// fresh interface object.
    #[allow(non_snake_case)]
    pub fn QueryInterface_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let riid = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let ppv = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let mut ret = S_OK;
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            ret = E_POINTER;
        } else if let Some(iid) = read_guid(ctx, riid) {
            let class = crate::Ptr::<GUID>::new(this.wrapping_add(CLASS_OFF)).read(&ctx.memory);
            log::debug!("dmusic obj QI this={this:#x} iid={iid:?} class={class:?}");
            if iid_matches(&iid, &[IID_IDirectMusicObject]) {
                if crate::Ptr::<u32>::new(ppv)
                    .write(&mut ctx.memory, this)
                    .is_none()
                {
                    ret = E_POINTER;
                } else {
                    add_ref_object(this);
                }
            } else if iid == IID_IPersistStream || iid == IID_IPersist {
                ret = super::persist_stream::create_for(ctx, riid, ppv, this);
            } else if class == Some(CLSID_DirectMusicBand) && iid == IID_IDirectMusicBand {
                ret = super::band::create_for(ctx, riid, ppv, this);
            } else if class == Some(CLSID_DirectMusicCollection)
                && iid == IID_IDirectMusicCollection
            {
                ret = super::collection::create_for(ctx, riid, ppv, this);
            } else if class == Some(CLSID_DirectMusicStyle) && iid == IID_IDirectMusicStyle {
                ret = super::style::create(ctx, riid, ppv);
            } else if class == Some(CLSID_DirectMusicChordMap) && iid == IID_IDirectMusicChordMap {
                ret = super::chordmap::create(ctx, riid, ppv);
            } else {
                if crate::Ptr::<u32>::new(ppv)
                    .write(&mut ctx.memory, 0)
                    .is_none()
                {
                    ret = E_POINTER;
                } else {
                    ret = E_NOINTERFACE;
                }
            }
        } else {
            let _ = crate::Ptr::<u32>::new(ppv).write(&mut ctx.memory, 0);
            ret = E_POINTER;
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    vtable!(
        DMUSIC_OBJ_VTABLE,
        get_vtable,
        0xfafc_a000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            GetDescriptor_stub,
            SetDescriptor_stub,
            ParseDescriptor_stub,
        ]
    );

    /// CoCreateInstance entry for a content class: only `IDirectMusicObject`,
    /// `IPersistStream`, or the matching class interface can be the initial
    /// interface, mirroring `music_object::create`.
    pub fn create(ctx: &mut Context, riid: u32, ppv: u32, class: GUID) -> u32 {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return E_POINTER;
        }
        let ppv_out = crate::Ptr::<u32>::new(ppv);
        let Some(iid) = read_guid(ctx, riid) else {
            if ppv_out.write(&mut ctx.memory, 0).is_none() {
                return E_POINTER;
            }
            return E_NOINTERFACE;
        };
        if iid_matches(&iid, &[IID_IDirectMusicObject]) {
            let Some(obj) = new(ctx, class) else {
                if ppv_out.write(&mut ctx.memory, 0).is_none() {
                    return E_POINTER;
                }
                return E_OUTOFMEMORY;
            };
            if ppv_out.write(&mut ctx.memory, obj).is_none() {
                return E_POINTER;
            }
            S_OK
        } else if iid == IID_IPersistStream || iid == IID_IPersist {
            super::persist_stream::create(ctx, riid, ppv)
        } else if class == CLSID_DirectMusicBand && iid == IID_IDirectMusicBand {
            super::band::create(ctx, riid, ppv)
        } else if class == CLSID_DirectMusicCollection && iid == IID_IDirectMusicCollection {
            super::collection::create(ctx, riid, ppv)
        } else if class == CLSID_DirectMusicStyle && iid == IID_IDirectMusicStyle {
            super::style::create(ctx, riid, ppv)
        } else if class == CLSID_DirectMusicChordMap && iid == IID_IDirectMusicChordMap {
            super::chordmap::create(ctx, riid, ppv)
        } else if ppv_out.write(&mut ctx.memory, 0).is_none() {
            E_POINTER
        } else {
            E_NOINTERFACE
        }
    }
}

/// `IDirectMusicBand`: `CreateSegment` produces a playable segment for the
/// band's instruments; `Download`/`Unload` only move data to the performance,
/// which the emulation has no real audio path for, so they no-op.
pub mod band {
    use super::*;

    query_interface!(QueryInterface_stub, &[IID_IDirectMusicBand]);

    /// CreateSegment(this, ppSegment): hand back an emulated segment object.
    #[allow(non_snake_case)]
    pub fn CreateSegment_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let pp_segment = ctx.memory.read::<u32>(esp.wrapping_add(8));
        // The produced segment shares the band's document so `PlaySegment`
        // can find the instruments it plays.
        let doc = doc_of(ctx, this);
        let ret = super::alloc_doc_to(ctx, pp_segment, super::segment::get_vtable, doc);
        let obj = crate::Ptr::<u32>::new(pp_segment)
            .read(&ctx.memory)
            .unwrap_or(0);
        log::debug!("dmusic band CreateSegment seg={obj:#x} (ret={return_addr:#x}) = {ret:#x}");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    /// One `LIST lbin` instrument: the `bins` DMUS_IO_INSTRUMENT header
    /// fields plus the `DMRF` reference's filename (usually a `.dls`
    /// collection the band resolves through the loader).
    pub(crate) struct DmbdInstrument {
        pub patch: u32,
        pub channel: u32,
        pub file_name: String,
    }

    /// Parse a `RIFF DMBD` band document's `LIST lbil` into its `LIST lbin`
    /// instrument entries.
    pub(crate) fn dmbd_instruments(data: &[u8]) -> Vec<DmbdInstrument> {
        if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"DMBD" {
            return Vec::new();
        }
        let riff_size = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
        let top_end = (8 + riff_size).min(data.len());
        let mut out = Vec::new();
        let mut off = 12usize;
        while off + 8 <= top_end {
            let size = u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap()) as usize;
            let body = off + 8;
            if &data[off..off + 4] == b"LIST"
                && body + 4 <= data.len()
                && &data[body..body + 4] == b"lbil"
            {
                let lbil_end = (body + 4 + size.saturating_sub(4)).min(data.len());
                let mut inner = body + 4;
                while inner + 12 <= lbil_end {
                    let isz =
                        u32::from_le_bytes(data[inner + 4..inner + 8].try_into().unwrap()) as usize;
                    if &data[inner..inner + 4] == b"LIST"
                        && inner + 12 <= data.len()
                        && &data[inner + 8..inner + 12] == b"lbin"
                    {
                        out.push(parse_lbin(data, inner + 12, lbil_end));
                    }
                    inner += 8 + ((isz + 1) & !1);
                }
                return out;
            }
            off = body + ((size + 1) & !1);
        }
        out
    }

    /// Read one `LIST lbin` body: the `bins` header (dwPatch at +0,
    /// dwPChannel at +0x18) and the `LIST DMRF` `file` name.
    fn parse_lbin(data: &[u8], start: usize, end: usize) -> DmbdInstrument {
        let end = end.min(data.len());
        let mut inst = DmbdInstrument {
            patch: 0,
            channel: 0,
            file_name: String::new(),
        };
        let mut off = start;
        while off + 8 <= end {
            let size = u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap()) as usize;
            let body = off + 8;
            let body_end = (body + size).min(data.len());
            match &data[off..off + 4] {
                b"bins" if size >= 0x20 => {
                    inst.patch = u32::from_le_bytes(data[body..body + 4].try_into().unwrap());
                    inst.channel =
                        u32::from_le_bytes(data[body + 0x18..body + 0x1c].try_into().unwrap());
                }
                b"LIST" if body + 4 <= data.len() && &data[body..body + 4] == b"DMRF" => {
                    inst.file_name = dmrf_file_name(data, body + 4, body_end);
                }
                _ => {}
            }
            off = body + ((size + 1) & !1);
        }
        inst
    }

    /// Pull the UTF-16 `file` name out of a `LIST DMRF` body.
    pub(crate) fn dmrf_file_name(data: &[u8], start: usize, end: usize) -> String {
        let end = end.min(data.len());
        let mut off = start;
        while off + 8 <= end {
            let size = u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap()) as usize;
            let body = off + 8;
            if &data[off..off + 4] == b"file" {
                let n = size.min(end.saturating_sub(body)) / 2;
                let units: Vec<u16> = data[body..body + n * 2]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                return String::from_utf16_lossy(&units)
                    .trim_end_matches('\0')
                    .to_string();
            }
            off = body + ((size + 1) & !1);
        }
        String::new()
    }

    /// Download(this, pPerformance): resolve each instrument's `DMRF`
    /// `.dls` reference to a collection, match the `bins` patch to an
    /// `insh` bank/program, and download it onto the performance's port
    /// under the instrument's `dwPChannel`.
    #[allow(non_snake_case)]
    pub fn Download_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let perf = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let instruments = docs()
            .get(&doc_of(ctx, this))
            .map(|d| dmbd_instruments(&d.data))
            .unwrap_or_default();
        download_instruments(ctx, perf, &instruments);
        log::debug!(
            "dmusic band Download this={this:#x} instruments={} (ret={return_addr:#x})",
            instruments.len()
        );
        ctx.cpu.regs.eax = S_OK;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    stub!(Unload_stub, 2);

    vtable!(
        BAND_VTABLE,
        get_vtable,
        0xfafc_b000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            CreateSegment_stub,
            Download_stub,
            Unload_stub,
        ]
    );

    pub fn create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
        create_for(ctx, riid, ppv, 0)
    }

    /// `create` for a sibling interface on an existing object: the new band
    /// shares `doc`'s loaded `.bnd` data like `persist_stream::create_for`.
    pub fn create_for(ctx: &mut Context, riid: u32, ppv: u32, doc: u32) -> u32 {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return E_POINTER;
        }
        let ppv_out = crate::Ptr::<u32>::new(ppv);
        match read_guid(ctx, riid) {
            Some(iid) if iid_matches(&iid, &[IID_IDirectMusicBand]) => {
                super::alloc_doc_to(ctx, ppv, get_vtable, doc)
            }
            _ => {
                if ppv_out.write(&mut ctx.memory, 0).is_none() {
                    E_POINTER
                } else {
                    E_NOINTERFACE
                }
            }
        }
    }

    /// Allocate a band for a caller that produces one directly (a style's
    /// `GetBand`) rather than through `QueryInterface`.
    pub fn create_direct(ctx: &mut Context, ppv: u32) -> u32 {
        super::alloc_doc_to(ctx, ppv, get_vtable, 0)
    }
}

/// `IDirectMusicStyle`: `GetBand`/`GetMotif`/`GetChordMap` return real emulated
/// objects so callers can compose with them; the query and enumeration methods
/// answer with empty results.
pub mod style {
    use super::*;

    query_interface!(QueryInterface_stub, &[IID_IDirectMusicStyle]);

    /// GetBand(this, wIndex, ppBand): produce a band object.
    #[allow(non_snake_case)]
    pub fn GetBand_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let pp_band = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let ret = super::band::create_direct(ctx, pp_band);
        log::debug!("dmusic style GetBand (ret={return_addr:#x}) = {ret:#x}");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    stub_out!(EnumBand_stub, 3, 2, S_FALSE);
    stub_out!(GetDefaultBand_stub, 2, 1, S_FALSE);
    stub_out!(EnumMotif_stub, 3, 2, S_FALSE);

    /// GetMotif(this, wIndex, ppMotif): a motif plays as a segment that
    /// shares the style's document; record which motif index it selected so
    /// the sequencer picks the right pattern when it's played.
    #[allow(non_snake_case)]
    pub fn GetMotif_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let name_addr = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let pp_motif = ctx.memory.read::<u32>(esp.wrapping_add(12));
        // pwszName selects a motif pattern by its `UNAM` name.
        let mut name = String::new();
        if name_addr != 0 {
            let mut units = Vec::new();
            for i in 0..260u32 {
                match crate::Ptr::<u16>::new(name_addr.wrapping_add(i * 2)).read(&ctx.memory) {
                    Some(0) | None => break,
                    Some(u) => units.push(u),
                }
            }
            name = String::from_utf16_lossy(&units);
        }
        let doc = doc_of(ctx, this);
        if !crate::ddraw::guest_range(ctx, pp_motif, 4) {
            ctx.cpu.regs.eax = E_POINTER;
            ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
            return ctx.indirect(return_addr);
        }
        // The returned segment shares the doc that holds the named motif:
        // normally the style's own doc, but fall back to any loaded style doc
        // that has the pattern — the game may have loaded the .sty through a
        // sibling object, so the caller's doc key isn't always the one that
        // holds it.
        let (motif_doc, position) = {
            let docs = docs();
            let find = |d: &Doc| {
                d.patterns
                    .iter()
                    .filter(|p| p.motif)
                    .position(|p| p.name.eq_ignore_ascii_case(&name))
                    .map(|i| i as u32)
            };
            match docs.get(&doc).and_then(|d| find(d).map(|p| (doc, p))) {
                Some(hit) => hit,
                None => {
                    let hit = docs.iter().find_map(|(k, d)| find(d).map(|p| (*k, p)));
                    if hit.is_none() {
                        let names: Vec<&str> = docs
                            .values()
                            .flat_map(|d| {
                                d.patterns
                                    .iter()
                                    .filter(|p| p.motif)
                                    .map(|p| p.name.as_str())
                            })
                            .collect();
                        log::debug!("dmusic GetMotif {name:?} no match in {names:?}");
                    }
                    match hit {
                        Some(h) => h,
                        None => (doc, u32::MAX),
                    }
                }
            }
        };
        let ret = super::alloc_doc_to(ctx, pp_motif, super::segment::get_vtable, motif_doc);
        if ret == S_OK
            && position != u32::MAX
            && let Some(obj) = crate::Ptr::<u32>::new(pp_motif).read(&ctx.memory)
            && obj != 0
        {
            SEG_MOTIF
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(obj, position);
        }
        let obj = crate::Ptr::<u32>::new(pp_motif)
            .read(&ctx.memory)
            .unwrap_or(0);
        log::debug!(
            "dmusic style GetMotif {name:?} -> motif {position:?} seg={obj:#x} doc={doc:#x} (ret={return_addr:#x}) = {ret:#x}"
        );
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    stub_out!(GetDefaultChordMap_stub, 2, 1, S_FALSE);
    stub_out!(EnumChordMap_stub, 3, 2, S_FALSE);

    /// GetChordMap(this, pwszName, ppChordMap): produce a chord map object.
    #[allow(non_snake_case)]
    pub fn GetChordMap_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let pp_chordmap = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let ret = super::chordmap::create_direct(ctx, pp_chordmap);
        log::debug!("dmusic style GetChordMap (ret={return_addr:#x}) = {ret:#x}");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    stub_out!(GetTimeSignature_stub, 2, 1);

    /// GetEmbellishmentLength(this, dwType, dwLevel, pdwMin, pdwMax): zero the
    /// min and max out pointers.
    #[allow(non_snake_case)]
    pub fn GetEmbellishmentLength_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let mut ret = S_OK;
        for off in [16u32, 20u32] {
            let out = ctx.memory.read::<u32>(esp.wrapping_add(off));
            if out != 0
                && crate::Ptr::<u32>::new(out)
                    .write(&mut ctx.memory, 0)
                    .is_none()
            {
                ret = E_POINTER;
            }
        }
        log::debug!("dmusic style GetEmbellishmentLength (ret={return_addr:#x})");
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(6 * 4);
        ctx.indirect(return_addr)
    }

    // GetTempo(this, pTempo): the out param is a double.
    stub_out!(GetTempo_stub, 2, 1, S_OK, u64);

    vtable!(
        STYLE_VTABLE,
        get_vtable,
        0xfafc_c000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            GetBand_stub,
            EnumBand_stub,
            GetDefaultBand_stub,
            EnumMotif_stub,
            GetMotif_stub,
            GetDefaultChordMap_stub,
            EnumChordMap_stub,
            GetChordMap_stub,
            GetTimeSignature_stub,
            GetEmbellishmentLength_stub,
            GetTempo_stub,
        ]
    );

    pub fn create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
        super::create_doc(ctx, riid, ppv, &[IID_IDirectMusicStyle], get_vtable, 0)
    }
}

/// `IDirectMusicChordMap`: `GetScale` writes a chord scale, which the stub
/// reports as zeroed.
pub mod chordmap {
    use super::*;

    query_interface!(QueryInterface_stub, &[IID_IDirectMusicChordMap]);

    stub_out!(GetScale_stub, 2, 1);

    vtable!(
        CHORDMAP_VTABLE,
        get_vtable,
        0xfafc_d000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            GetScale_stub,
        ]
    );

    pub fn create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
        super::create_doc(ctx, riid, ppv, &[IID_IDirectMusicChordMap], get_vtable, 0)
    }

    /// Allocate a chord map for a caller that produces one directly (a style's
    /// `GetChordMap`) rather than through `QueryInterface`.
    pub fn create_direct(ctx: &mut Context, ppv: u32) -> u32 {
        super::alloc_doc_to(ctx, ppv, get_vtable, 0)
    }
}

/// `IDirectMusicCollection`: the `.dls` downloads the game's bands point at.
/// The object is doc-linked so the `RIFF DLS ` a `IPersistStream::Load` or
/// the loader's file path produced is shared by every sibling interface.
pub mod collection {
    use super::*;

    /// `DMUS_E_INVALIDPATCH` — the patch no instrument in the collection
    /// matches.
    const DMUS_E_INVALIDPATCH: u32 = 0x8417_1167;

    /// Decode a `dwPatch` (band `bins`/`GetInstrument` argument) into the
    /// `(bank, program)` an `insh` header carries. MM2's authored bands use
    /// `(bank << 8) | program`; the DLS standard splits bank LSB at bits
    /// 16..23. Try both, preferring the MM2 layout.
    pub(super) fn find_index(doc: &Doc, patch: u32) -> Option<usize> {
        let decodes = [
            ((patch >> 8) & 0xff, patch & 0xff),
            ((patch >> 16) & 0x7f, patch & 0x7f),
            (0, patch & 0x7f),
        ];
        for (bank, program) in decodes {
            if let Some(i) = doc
                .instruments
                .iter()
                .position(|i| i.bank == bank && i.program == program)
            {
                return Some(i);
            }
        }
        None
    }

    /// QueryInterface: the collection interface returns `this`; the
    /// `IDirectMusicObject`/`IPersistStream` siblings delegate to doc-linked
    /// objects like the segment's QI does.
    #[allow(non_snake_case)]
    pub fn QueryInterface_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let riid = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let ppv = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let mut ret = S_OK;
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            ret = E_POINTER;
        } else if let Some(iid) = read_guid(ctx, riid) {
            if iid_matches(&iid, &[IID_IDirectMusicCollection]) {
                if crate::Ptr::<u32>::new(ppv)
                    .write(&mut ctx.memory, this)
                    .is_none()
                {
                    ret = E_POINTER;
                } else {
                    add_ref_object(this);
                }
            } else if iid == IID_IDirectMusicObject {
                let doc = doc_of(ctx, this);
                ret = super::music_object::create_for(ctx, riid, ppv, doc);
            } else if iid == IID_IPersistStream || iid == IID_IPersist {
                let doc = doc_of(ctx, this);
                ret = super::persist_stream::create_for(ctx, riid, ppv, doc);
            } else {
                if crate::Ptr::<u32>::new(ppv)
                    .write(&mut ctx.memory, 0)
                    .is_none()
                {
                    ret = E_POINTER;
                } else {
                    ret = E_NOINTERFACE;
                }
            }
        } else {
            let _ = crate::Ptr::<u32>::new(ppv).write(&mut ctx.memory, 0);
            ret = E_POINTER;
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    /// GetInstrument(this, dwPatch, ppInstrument): match the loaded
    /// collection's `insh` bank/program against the patch and hand back an
    /// `IDirectMusicInstrument` bound to the document.
    #[allow(non_snake_case)]
    pub fn GetInstrument_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let patch = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let ppv = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let doc = doc_of(ctx, this);
        let found = docs()
            .get(&doc)
            .and_then(|d| find_index(d, patch))
            .map(|i| i as u32);
        let ret = match found {
            Some(_) => super::instrument::create(ctx, ppv, patch, doc),
            None => {
                if crate::Ptr::<u32>::new(ppv)
                    .write(&mut ctx.memory, 0)
                    .is_none()
                {
                    E_POINTER
                } else {
                    DMUS_E_INVALIDPATCH
                }
            }
        };
        log::debug!(
            "dmusic collection GetInstrument this={this:#x} patch={patch:#x} (ret={return_addr:#x}) = {ret:#x}"
        );
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    /// EnumInstrument(this, dwIndex, pdwPatch, pwszName, dwNameLength):
    /// report the index-th instrument's patch and name; `S_FALSE` past the
    /// end, like the real collection.
    #[allow(non_snake_case)]
    pub fn EnumInstrument_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let index = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let p_patch = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let p_name = ctx.memory.read::<u32>(esp.wrapping_add(16));
        let name_len = ctx.memory.read::<u32>(esp.wrapping_add(20));
        let doc = doc_of(ctx, this);
        let docs = docs();
        let found = docs
            .get(&doc)
            .and_then(|d| d.instruments.get(index as usize));
        let mut ret = S_OK;
        match found {
            Some(inst) => {
                let patch = (inst.bank << 8) | inst.program;
                if p_patch != 0
                    && crate::Ptr::<u32>::new(p_patch)
                        .write(&mut ctx.memory, patch)
                        .is_none()
                {
                    ret = E_POINTER;
                }
                if p_name != 0 {
                    for (i, unit) in inst
                        .name
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .take(name_len as usize)
                        .enumerate()
                    {
                        if crate::Ptr::<u16>::new(p_name.wrapping_add(i as u32 * 2))
                            .write(&mut ctx.memory, unit)
                            .is_none()
                        {
                            ret = E_POINTER;
                            break;
                        }
                    }
                }
            }
            None => ret = S_FALSE,
        }
        log::debug!(
            "dmusic collection EnumInstrument idx={index} (ret={return_addr:#x}) = {ret:#x}"
        );
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(6 * 4);
        ctx.indirect(return_addr)
    }

    vtable!(
        COLLECTION_VTABLE,
        get_vtable,
        0xfafc_e000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            GetInstrument_stub,
            EnumInstrument_stub,
        ]
    );

    pub fn create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
        create_for(ctx, riid, ppv, 0)
    }

    /// `create` for a sibling interface on an existing object: the new
    /// collection shares `doc`'s loaded `.dls` data.
    pub fn create_for(ctx: &mut Context, riid: u32, ppv: u32, doc: u32) -> u32 {
        create_doc(
            ctx,
            riid,
            ppv,
            &[IID_IDirectMusicCollection],
            get_vtable,
            doc,
        )
    }
}

/// `IDirectMusicInstrument`: a patch entry inside a collection. The object
/// body is `{vtable, patch, doc}` so `GetPatch`/`SetPatch` round-trip and a
/// later download step can find the regions.
pub mod instrument {
    use super::*;

    /// The patch field offset in the object body.
    const PATCH_OFF: u32 = 4;
    const BODY: u32 = 4 + 4 + 4;

    /// QueryInterface: `IDirectMusicInstrument` and `IUnknown` return `this`.
    #[allow(non_snake_case)]
    pub fn QueryInterface_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let riid = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let ppv = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let mut ret = S_OK;
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            ret = E_POINTER;
        } else if let Some(iid) = read_guid(ctx, riid) {
            if iid_matches(&iid, &[IID_IDirectMusicInstrument]) {
                if crate::Ptr::<u32>::new(ppv)
                    .write(&mut ctx.memory, this)
                    .is_none()
                {
                    ret = E_POINTER;
                } else {
                    add_ref_object(this);
                }
            } else {
                if crate::Ptr::<u32>::new(ppv)
                    .write(&mut ctx.memory, 0)
                    .is_none()
                {
                    ret = E_POINTER;
                } else {
                    ret = E_NOINTERFACE;
                }
            }
        } else {
            let _ = crate::Ptr::<u32>::new(ppv).write(&mut ctx.memory, 0);
            ret = E_POINTER;
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    /// GetPatch(this, pdwPatch): the patch the instrument was created for.
    #[allow(non_snake_case)]
    pub fn GetPatch_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let out = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let patch = crate::Ptr::<u32>::new(this.wrapping_add(PATCH_OFF)).read(&ctx.memory);
        let mut ret = S_OK;
        match (out != 0, patch) {
            (true, Some(patch)) => {
                if crate::Ptr::<u32>::new(out)
                    .write(&mut ctx.memory, patch)
                    .is_none()
                {
                    ret = E_POINTER;
                }
            }
            _ => ret = E_POINTER,
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    /// SetPatch(this, dwPatch): update the stored patch.
    #[allow(non_snake_case)]
    pub fn SetPatch_stub(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let patch = ctx.memory.read::<u32>(esp.wrapping_add(8));
        let ret = match crate::Ptr::<u32>::new(this.wrapping_add(PATCH_OFF))
            .write(&mut ctx.memory, patch)
        {
            Some(_) => S_OK,
            None => E_POINTER,
        };
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    vtable!(
        INSTRUMENT_VTABLE,
        get_vtable,
        0xfafc_f000,
        [
            QueryInterface_stub,
            AddRef_stub,
            Release_stub,
            GetPatch_stub,
            SetPatch_stub,
        ]
    );

    /// Allocate an instrument object for `patch` bound to collection `doc`.
    pub fn create(ctx: &mut Context, ppv: u32, patch: u32, doc: u32) -> u32 {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return E_POINTER;
        }
        let out = crate::Ptr::<u32>::new(ppv);
        let vtable = get_vtable(ctx);
        if vtable == 0 {
            if out.write(&mut ctx.memory, 0).is_none() {
                return E_POINTER;
            }
            return E_OUTOFMEMORY;
        }
        let kernel32 = kernel32::lock();
        let addr = match kernel32.process_heap.try_alloc(&mut ctx.memory, BODY) {
            Some(a) => a,
            None => {
                drop(kernel32);
                if out.write(&mut ctx.memory, 0).is_none() {
                    return E_POINTER;
                }
                return E_OUTOFMEMORY;
            }
        };
        drop(kernel32);
        ctx.memory.write::<u32>(addr, vtable);
        ctx.memory.write::<u32>(addr + PATCH_OFF, patch);
        ctx.memory.write::<u32>(addr + 8, doc);
        register_object(addr);
        if out.write(&mut ctx.memory, addr).is_none() {
            return E_POINTER;
        }
        S_OK
    }
}

/// `CoCreateInstance` entry for a DirectMusic content class. Returns `Some(hr)`
/// for a class the emulation answers, `None` for anything else.
pub fn create_object(ctx: &mut Context, riid: u32, ppv: u32, clsid: GUID) -> Option<u32> {
    let known = clsid == CLSID_DirectMusicStyle
        || clsid == CLSID_DirectMusicBand
        || clsid == CLSID_DirectMusicChordMap
        || clsid == CLSID_DirectMusicCollection
        || is_track_class(clsid);
    if !known {
        return None;
    }
    Some(dmusic_obj::create(ctx, riid, ppv, clsid))
}

/// The `d2ac28xx-b39b-11d1-8704-00600893b1bd` family holds the performance
/// classes and every track/segment state class the loader can instantiate; any
/// of them resolves to the generic content object.
fn is_track_class(clsid: GUID) -> bool {
    const DM8_TAIL: [u8; 8] = [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd];
    clsid.data1 >> 16 == 0xd2ac
        && clsid.data2 == 0xb39b
        && clsid.data3 == 0x11d1
        && clsid.data4 == DM8_TAIL
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime::{BlockCache, CPU, Context, Memory};
    use zerocopy::IntoBytes;

    fn context() -> Context {
        Context {
            cpu: CPU::default(),
            thread_handle: 0,
            thread_id: 0,
            memory: Memory::leak_new(0x4000),
            blocks: &[],
            cache: BlockCache::default(),
            recent: [Context::return_from_x86; 4],
        }
    }

    fn test_heap() {
        crate::kernel32::ensure_test_state();
        let mut k32 = crate::kernel32::lock();
        k32.process_heap = crate::heap::Heap::new(0x1000, 0x1000);
        // The fresh heap recycles object addresses, so document state keyed
        // by address must not carry over between tests.
        docs().clear();
        DOC_OBJS.lock().unwrap_or_else(|e| e.into_inner()).clear();
        DOC_REFS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    fn write_guid(ctx: &mut Context, addr: u32, guid: &GUID) {
        ctx.memory.write::<GUID>(addr, *guid);
    }

    /// Call a raw vtable `ContFn` with a return address and args on a stack
    /// in guest memory; the unknown return address lands on `halt`.
    fn call_raw(ctx: &mut Context, f: ContFn, args: &[u32]) {
        const ESP: u32 = 0x3e00;
        ctx.cpu.regs.esp = ESP;
        ctx.memory.write::<u32>(ESP, 0);
        for (i, &arg) in args.iter().enumerate() {
            ctx.memory.write::<u32>(ESP + 4 * (i as u32 + 1), arg);
        }
        f(ctx);
    }

    fn block_alive(addr: u32) -> bool {
        crate::kernel32::lock()
            .process_heap
            .block_size(addr)
            .is_some()
    }

    #[test]
    fn stub_objects_count_real_references() {
        // Objects created through CoCreateInstance start at refs=1,
        // QueryInterface AddRefs the returned pointer, and the shared
        // Release frees the heap block when the count reaches zero.
        let mut ctx = context();
        test_heap();

        const PPV: u32 = 0x3000;
        const RIID: u32 = 0x3800;
        write_guid(&mut ctx, RIID, &IID_IDirectMusicPerformance);
        assert_eq!(performance::create(&mut ctx, RIID, PPV), S_OK);
        let perf = ctx.memory.read::<u32>(PPV);
        assert_ne!(perf, 0);
        assert!(block_alive(perf));

        write_guid(&mut ctx, RIID, &IID_IUnknown);
        call_raw(
            &mut ctx,
            performance::QueryInterface_stub,
            &[perf, RIID, PPV + 4],
        );
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        assert_eq!(ctx.memory.read::<u32>(PPV + 4), perf);

        call_raw(&mut ctx, AddRef_stub, &[perf]);
        assert_eq!(ctx.cpu.regs.eax, 3);
        call_raw(&mut ctx, Release_stub, &[perf]);
        assert_eq!(ctx.cpu.regs.eax, 2);
        call_raw(&mut ctx, Release_stub, &[perf]);
        assert_eq!(ctx.cpu.regs.eax, 1);
        call_raw(&mut ctx, Release_stub, &[perf]);
        assert_eq!(ctx.cpu.regs.eax, 0);
        assert!(!block_alive(perf));
    }

    #[test]
    fn custom_query_interfaces_addref_this() {
        // The hand-rolled QueryInterface bodies (music_object here) return
        // `this` for their own IIDs and must AddRef it; the delegated
        // `create` branches hand back a fresh registered object.
        let mut ctx = context();
        test_heap();

        const PPV: u32 = 0x3000;
        const RIID: u32 = 0x3800;
        write_guid(&mut ctx, RIID, &IID_IDirectMusicObject);
        assert_eq!(music_object::create(&mut ctx, RIID, PPV), S_OK);
        let obj = ctx.memory.read::<u32>(PPV);
        assert_ne!(obj, 0);

        call_raw(
            &mut ctx,
            music_object::QueryInterface_stub,
            &[obj, RIID, PPV + 4],
        );
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        assert_eq!(ctx.memory.read::<u32>(PPV + 4), obj);

        call_raw(&mut ctx, Release_stub, &[obj]);
        assert_eq!(ctx.cpu.regs.eax, 1);
        call_raw(&mut ctx, Release_stub, &[obj]);
        assert_eq!(ctx.cpu.regs.eax, 0);
        assert!(!block_alive(obj));
    }

    #[test]
    fn content_objects_report_their_class() {
        // The game instantiates Style/Band/ChordMap by CLSID for
        // IDirectMusicObject; GetDescriptor must report the class it was
        // created for so the loader routes the loaded stream correctly.
        let mut ctx = context();
        test_heap();

        const PPV: u32 = 0x3000;
        const RIID: u32 = 0x3800;
        const DESC: u32 = 0x3c00;
        for class in [CLSID_DirectMusicStyle, CLSID_DirectMusicBand] {
            write_guid(&mut ctx, RIID, &IID_IDirectMusicObject);
            assert_eq!(
                create_object(&mut ctx, RIID, PPV, class),
                Some(S_OK),
                "{class:?}"
            );
            let obj = ctx.memory.read::<u32>(PPV);
            assert_ne!(obj, 0);

            // DMUS_OBJECTDESC: dwSize, dwValidData, guidClass at +24.
            ctx.memory.write::<u32>(DESC, DMUS_OBJECTDESC_SIZE);
            ctx.memory.write::<u32>(DESC + 4, 0);
            call_raw(&mut ctx, dmusic_obj::GetDescriptor_stub, &[obj, DESC]);
            assert_eq!(ctx.cpu.regs.eax, S_OK);
            assert_eq!(
                ctx.memory.read::<u32>(DESC + 4) & DMUS_OBJ_CLASS,
                DMUS_OBJ_CLASS
            );
            assert_eq!(
                crate::Ptr::<GUID>::new(DESC + DMUS_OBJECTDESC_CLASS_OFFSET).read(&ctx.memory),
                Some(class),
            );

            // QueryInterface for IPersistStream and the class interface must
            // produce fresh interface objects.
            write_guid(&mut ctx, RIID, &IID_IDirectMusicBand);
            call_raw(
                &mut ctx,
                dmusic_obj::QueryInterface_stub,
                &[obj, RIID, PPV + 4],
            );
            if class == CLSID_DirectMusicBand {
                assert_eq!(ctx.cpu.regs.eax, S_OK);
                let band = ctx.memory.read::<u32>(PPV + 4);
                assert_ne!(band, 0);
                assert_ne!(band, obj);
            } else {
                assert_eq!(ctx.cpu.regs.eax, E_NOINTERFACE);
            }
        }
    }

    #[test]
    fn band_download_sees_its_loaded_instrument_list() {
        // A band created through dmusic_obj::QueryInterface shares the
        // loaded .bnd document, so Download can walk `LIST lbil`'s
        // `LIST lbin` instrument entries.
        let mut ctx = context();
        test_heap();

        // RIFF DMBD { LIST lbil { LIST lbin{bins + DMRF.file} x2 } }
        let mut lbil = b"lbil".to_vec();
        for patch in [0x23du32, 0x400] {
            let mut lbin = b"lbin".to_vec();
            lbin.extend_from_slice(b"bins\x28\x00\x00\x00");
            let mut bins = [0u8; 40];
            bins[0..4].copy_from_slice(&patch.to_le_bytes());
            bins[0x18..0x1c].copy_from_slice(&0xe3u32.to_le_bytes());
            lbin.extend_from_slice(&bins);
            // LIST DMRF { file "BackOffDls.dls" }
            let mut dmrf = b"DMRF".to_vec();
            let name: Vec<u16> = "BackOffDls.dls\0".encode_utf16().collect();
            dmrf.extend_from_slice(b"file");
            dmrf.extend_from_slice(&((name.len() * 2) as u32).to_le_bytes());
            for u in &name {
                dmrf.extend_from_slice(&u.to_le_bytes());
            }
            let mut dlist = b"LIST    ".to_vec();
            dlist.extend_from_slice(&dmrf);
            let n = dlist.len() as u32 - 8;
            dlist[4..8].copy_from_slice(&n.to_le_bytes());
            lbin.extend_from_slice(&dlist);

            let mut entry = b"LIST    ".to_vec();
            entry.extend_from_slice(&lbin);
            let n = entry.len() as u32 - 8;
            entry[4..8].copy_from_slice(&n.to_le_bytes());
            lbil.extend_from_slice(&entry);
        }
        let mut body = b"DMBD".to_vec();
        body.extend_from_slice(b"LIST    ");
        let n = lbil.len() as u32;
        let at = body.len() - 4;
        body[at..at + 4].copy_from_slice(&n.to_le_bytes());
        body.extend_from_slice(&lbil);
        let mut data = b"RIFF    ".to_vec();
        data.extend_from_slice(&body);
        let n = data.len() as u32 - 8;
        data[4..8].copy_from_slice(&n.to_le_bytes());

        let instruments = band::dmbd_instruments(&data);
        assert_eq!(instruments.len(), 2);
        assert_eq!(instruments[0].patch, 0x23d);
        assert_eq!(instruments[0].channel, 0xe3);
        assert_eq!(instruments[0].file_name, "BackOffDls.dls");

        const PPV: u32 = 0x3000;
        const RIID: u32 = 0x3800;
        write_guid(&mut ctx, RIID, &IID_IDirectMusicObject);
        assert_eq!(
            create_object(&mut ctx, RIID, PPV, CLSID_DirectMusicBand),
            Some(S_OK)
        );
        let obj = ctx.memory.read::<u32>(PPV);
        docs().insert(obj, parse_doc(&data));

        write_guid(&mut ctx, RIID, &IID_IDirectMusicBand);
        call_raw(
            &mut ctx,
            dmusic_obj::QueryInterface_stub,
            &[obj, RIID, PPV + 4],
        );
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        let band = ctx.memory.read::<u32>(PPV + 4);
        assert_ne!(band, 0);
        // The band's +4 doc key resolves to the loaded .bnd document.
        assert_eq!(doc_of(&ctx, band), obj);

        call_raw(&mut ctx, band::Download_stub, &[band, 0x4400]);
        assert_eq!(ctx.cpu.regs.eax, S_OK);
    }

    #[test]
    fn port_get_format_reports_the_synth_format() {
        // GetFormat(NULL, &size, &bufsize) reports the required format size
        // and a suggested buffer size; a second call with an 18-byte buffer
        // fills in a PCM WAVEFORMATEX. MM2's DMusicWaveBuffer::Create relies
        // on this query/fill pair to size its streaming buffer.
        let mut ctx = context();
        test_heap();

        const PPV: u32 = 0x3000;
        const RIID: u32 = 0x3800;
        const FMT: u32 = 0x3a00;
        const SIZE: u32 = 0x3b00;
        const BUFSIZE: u32 = 0x3b04;

        write_guid(&mut ctx, RIID, &IID_IDirectMusic);
        assert_eq!(
            create(
                &mut ctx,
                RIID,
                PPV,
                &[IID_IDirectMusic],
                directmusic::get_vtable
            ),
            S_OK
        );
        let dm = ctx.memory.read::<u32>(PPV);
        call_raw(
            &mut ctx,
            directmusic::CreatePort_stub,
            &[dm, 0, 0, PPV + 4, 0],
        );
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        let port = ctx.memory.read::<u32>(PPV + 4);
        assert_ne!(port, 0);

        // Query path: null format pointer reports the size requirements.
        call_raw(&mut ctx, port::GetFormat_stub, &[port, 0, SIZE, BUFSIZE]);
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        assert_eq!(ctx.memory.read::<u32>(SIZE), 18);
        assert_eq!(ctx.memory.read::<u32>(BUFSIZE), 22050 * 4);

        // Fill path: an 18-byte buffer receives the PCM format.
        ctx.memory.write::<u32>(SIZE, 18);
        call_raw(&mut ctx, port::GetFormat_stub, &[port, FMT, SIZE, BUFSIZE]);
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        assert_eq!(ctx.memory.read::<u16>(FMT), 1); // WAVE_FORMAT_PCM
        assert_eq!(ctx.memory.read::<u16>(FMT + 2), 2);
        assert_eq!(ctx.memory.read::<u32>(FMT + 4), 22050);

        // A too-small buffer is rejected after reporting the required size.
        ctx.memory.write::<u32>(SIZE, 8);
        call_raw(&mut ctx, port::GetFormat_stub, &[port, FMT, SIZE, BUFSIZE]);
        assert_eq!(ctx.cpu.regs.eax, E_INVALIDARG);
        assert_eq!(ctx.memory.read::<u32>(SIZE), 18);

        // A null size pointer cannot be answered at all.
        call_raw(&mut ctx, port::GetFormat_stub, &[port, 0, 0, BUFSIZE]);
        assert_eq!(ctx.cpu.regs.eax, E_POINTER);
    }

    #[test]
    fn loaded_doc_reports_its_segment_header() {
        // A RIFF DMSG chunk's segh feeds GetLength/GetRepeats on every
        // sibling interface sharing the document.
        let mut ctx = context();
        test_heap();
        const PPV: u32 = 0x3000;
        const RIID: u32 = 0x3800;
        const OUT: u32 = 0x3900;

        let mut data = b"RIFF    DMSG".to_vec();
        data.extend_from_slice(b"segh\x18\x00\x00\x00");
        data.extend_from_slice(&3u32.to_le_bytes()); // dwRepeats
        data.extend_from_slice(&0x100u32.to_le_bytes()); // mtLength
        data.extend_from_slice(&[0; 16]); // playStart/loopStart/loopEnd/resolution
        let riff_size = (data.len() - 8) as u32;
        data[4..8].copy_from_slice(&riff_size.to_le_bytes());

        write_guid(&mut ctx, RIID, &IID_IPersistStream);
        assert_eq!(persist_stream::create(&mut ctx, RIID, PPV), S_OK);
        let ps = ctx.memory.read::<u32>(PPV);
        docs().insert(doc_of(&ctx, ps), parse_doc(&data));

        // A sibling segment produced through the persist object shares it.
        write_guid(&mut ctx, RIID, &IID_IDirectMusicSegment);
        let doc = doc_of(&ctx, ps);
        assert_eq!(persist_stream::create_for(&mut ctx, RIID, PPV, doc), S_OK);
        let seg = ctx.memory.read::<u32>(PPV);
        call_raw(&mut ctx, segment::GetLength_stub, &[seg, OUT]);
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0x100);
        call_raw(&mut ctx, segment::GetRepeats_stub, &[seg, OUT]);
        assert_eq!(ctx.memory.read::<u32>(OUT), 3);

        // An unrelated segment reports defaults, not this document.
        write_guid(&mut ctx, RIID, &IID_IDirectMusicSegment);
        assert_eq!(segment::create(&mut ctx, RIID, PPV), S_OK);
        let seg = ctx.memory.read::<u32>(PPV);
        call_raw(&mut ctx, segment::GetLength_stub, &[seg, OUT]);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
    }

    #[test]
    fn document_outlives_the_released_root_interface() {
        // MM2 loads a song through a short-lived IPersistStream, releases it
        // and the aggregate's root object, and keeps the IDirectMusicSegment.
        // The parsed document must stay resolvable from the segment — the
        // root's block must not be recycled while siblings share its key,
        // or a later aggregate could inherit the document.
        let mut ctx = context();
        test_heap();
        const PPV: u32 = 0x3000;
        const RIID: u32 = 0x3800;

        let mut data = b"RIFF    DMSG".to_vec();
        data.extend_from_slice(b"segh\x18\x00\x00\x00");
        data.extend_from_slice(&[0; 24]);
        let riff_size = (data.len() - 8) as u32;
        data[4..8].copy_from_slice(&riff_size.to_le_bytes());

        // The aggregate root and a sibling interface sharing its document.
        write_guid(&mut ctx, RIID, &IID_IDirectMusicSegment);
        assert_eq!(segment::create(&mut ctx, RIID, PPV), S_OK);
        let seg = ctx.memory.read::<u32>(PPV);
        write_guid(&mut ctx, RIID, &IID_IPersistStream);
        call_raw(
            &mut ctx,
            segment::QueryInterface_stub,
            &[seg, RIID, PPV + 4],
        );
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        let ps = ctx.memory.read::<u32>(PPV + 4);
        assert_ne!(ps, 0);
        let doc = doc_of(&ctx, seg);
        assert_eq!(doc_of(&ctx, ps), doc);
        docs().insert(doc, parse_doc(&data));

        // Releasing the root keeps the document while the sibling lives.
        call_raw(&mut ctx, Release_stub, &[seg]);
        assert!(docs().contains_key(&doc));
        // ...and the root's block is not recycled — a new aggregate cannot
        // inherit its document key.
        assert!(block_alive(seg));

        // Releasing the last sibling drops the document.
        call_raw(&mut ctx, Release_stub, &[ps]);
        assert!(!docs().contains_key(&doc));
    }

    #[test]
    fn get_track_enumerates_loaded_tracks() {
        // A DMSG doc's trkl LIST feeds GetTrack: class filter + group mask +
        // index; out-of-range answers DMUS_E_NOT_FOUND and zeroes the out ptr.
        let mut ctx = context();
        test_heap();
        const PPV: u32 = 0x3000;
        const RIID: u32 = 0x3800;
        const GSEL: u32 = 0x3900; // rguidType
        const GDL: u32 = 0x3910; // GUID_Download
        const OUT: u32 = 0x3920;

        const CLSID_BAND_TRACK: GUID = GUID::new(
            0xd2ac_2894,
            0xb39b,
            0x11d1,
            [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
        );
        const CLSID_TEMPO_TRACK: GUID = GUID::new(
            0xd2ac_2885,
            0xb39b,
            0x11d1,
            [0x87, 0x04, 0x00, 0x60, 0x08, 0x93, 0xb1, 0xbd],
        );

        // LIST trkl { RIFF DMTK {trkh} ; RIFF DMTK {trkh} }
        let mut trkl = b"trkl".to_vec();
        for (clsid, group) in [
            (CLSID_BAND_TRACK, 1u32),
            (CLSID_TEMPO_TRACK, 0xffff_ffffu32),
        ] {
            let mut t = b"DMTK".to_vec();
            t.extend_from_slice(b"trkh\x20\x00\x00\x00");
            t.extend_from_slice(clsid.as_bytes());
            t.extend_from_slice(&0u32.to_le_bytes()); // dwPosition
            t.extend_from_slice(&group.to_le_bytes()); // dwGroupBits
            t.extend_from_slice(&[0; 8]); // ckid + ccbType
            let mut chunk = b"RIFF    ".to_vec();
            chunk.extend_from_slice(&t);
            let n = chunk.len() as u32 - 8;
            chunk[4..8].copy_from_slice(&n.to_le_bytes());
            trkl.extend_from_slice(&chunk);
        }
        let mut body = b"DMSG".to_vec();
        body.extend_from_slice(b"LIST    ");
        let n = trkl.len() as u32;
        let at = body.len() - 4;
        body[at..at + 4].copy_from_slice(&n.to_le_bytes());
        body.extend_from_slice(&trkl);
        let mut data = b"RIFF    ".to_vec();
        data.extend_from_slice(&body);
        let n = data.len() as u32 - 8;
        data[4..8].copy_from_slice(&n.to_le_bytes());

        write_guid(&mut ctx, RIID, &IID_IPersistStream);
        assert_eq!(persist_stream::create(&mut ctx, RIID, PPV), S_OK);
        let ps = ctx.memory.read::<u32>(PPV);
        let doc = doc_of(&ctx, ps);
        docs().insert(doc, parse_doc(&data));

        write_guid(&mut ctx, RIID, &IID_IDirectMusicSegment);
        assert_eq!(persist_stream::create_for(&mut ctx, RIID, PPV, doc), S_OK);
        let seg = ctx.memory.read::<u32>(PPV);

        // Band-track query: index 0 exists, index 1 does not.
        write_guid(&mut ctx, GSEL, &CLSID_BAND_TRACK);
        call_raw(
            &mut ctx,
            segment::GetTrack_stub,
            &[seg, GSEL, 0xffff_ffff, 0, OUT],
        );
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        let track = ctx.memory.read::<u32>(OUT);
        assert_ne!(track, 0);
        call_raw(
            &mut ctx,
            segment::GetTrack_stub,
            &[seg, GSEL, 0xffff_ffff, 1, OUT],
        );
        assert_eq!(ctx.cpu.regs.eax, DMUS_E_NOT_FOUND);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);

        // The band track supports the download param.
        write_guid(&mut ctx, GDL, &GUID_Download);
        call_raw(&mut ctx, track::IsParamSupported_stub, &[track, GDL]);
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        // An unrecognized param is not supported.
        write_guid(&mut ctx, GDL, &CLSID_TEMPO_TRACK);
        call_raw(&mut ctx, track::IsParamSupported_stub, &[track, GDL]);
        assert_eq!(ctx.cpu.regs.eax, S_FALSE);
    }

    #[test]
    fn unregistered_class_is_rejected() {
        // A GUID outside the DirectMusic content family is not ours to build.
        let mut ctx = context();
        test_heap();
        const PPV: u32 = 0x3000;
        const RIID: u32 = 0x3800;
        write_guid(&mut ctx, RIID, &IID_IDirectMusicObject);
        let other = GUID::new(0x1234_5678, 0, 0, [0; 8]);
        assert_eq!(create_object(&mut ctx, RIID, PPV, other), None);
    }

    /// Build a minimal `RIFF DLS ` document: `lins` instruments plus a `ptbl`
    /// cue pointing at one `wvpl` wave.
    fn dls_fixture() -> Vec<u8> {
        fn chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut c = tag.to_vec();
            c.extend_from_slice(&(body.len() as u32).to_le_bytes());
            c.extend_from_slice(body);
            if body.len() % 2 == 1 {
                c.push(0);
            }
            c
        }
        fn list(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut inner = tag.to_vec();
            inner.extend_from_slice(body);
            chunk(b"LIST", &inner)
        }
        // One region: keys 0-0x7f, velocity 0-0x7f, wsmp unity 60, wlnk -> cue 0.
        let mut rgnh = Vec::new();
        rgnh.extend_from_slice(&[0u8, 0, 0x7f, 0, 0, 0, 0x7f, 0, 0, 0, 0, 0]);
        let mut wsmp = Vec::new();
        wsmp.extend_from_slice(&20u32.to_le_bytes()); // cbSize
        wsmp.extend_from_slice(&60u16.to_le_bytes()); // usUnityNote
        wsmp.extend_from_slice(&0i16.to_le_bytes()); // sFineTune
        wsmp.extend_from_slice(&0i32.to_le_bytes()); // lAttenuation
        wsmp.extend_from_slice(&0u32.to_le_bytes()); // fulOptions
        wsmp.extend_from_slice(&0u32.to_le_bytes()); // cSampleLoops
        let mut wlnk = Vec::new();
        wlnk.extend_from_slice(&0u32.to_le_bytes()); // fulOptions
        wlnk.extend_from_slice(&0u16.to_le_bytes()); // usPhase
        wlnk.extend_from_slice(&0u32.to_le_bytes()); // ulChannel
        wlnk.extend_from_slice(&0u32.to_le_bytes()); // ulTableIndex
        // lart: one art1 CONNECTIONLIST {8, 3} — NONE->EG1 release 0.5 s,
        // NONE->EG1 sustain 50%, NONE->pan -10%.
        let mut art1 = Vec::new();
        art1.extend_from_slice(&8u32.to_le_bytes());
        art1.extend_from_slice(&3u32.to_le_bytes());
        for (src, dst, scale) in [
            (0u16, 0x0209u16, -78643200i32), // -1200 tc -> 0.5 s release
            (0, 0x020a, 327680000),          // 5000 x 0.01% -> 50% sustain
            (0, 0x0004, -65536000),          // -1000 x 0.01% -> -10% pan
        ] {
            art1.extend_from_slice(&src.to_le_bytes());
            art1.extend_from_slice(&0u16.to_le_bytes()); // usControl
            art1.extend_from_slice(&dst.to_le_bytes());
            art1.extend_from_slice(&0u16.to_le_bytes()); // usTransform
            art1.extend_from_slice(&scale.to_le_bytes());
        }
        let rgn_body = [
            &chunk(b"rgnh", &rgnh)[..],
            &chunk(b"wsmp", &wsmp)[..],
            &chunk(b"wlnk", &wlnk)[..],
            &list(b"lart", &chunk(b"art1", &art1))[..],
        ]
        .concat();
        // insh = {cRegions=1, ulBank=1, ulInstrument=0x18}: MM2 patch 0x118.
        let mut insh = Vec::new();
        insh.extend_from_slice(&1u32.to_le_bytes());
        insh.extend_from_slice(&1u32.to_le_bytes());
        insh.extend_from_slice(&0x18u32.to_le_bytes());
        // DLS INAM is a single-byte ZSTR.
        let name = b"GuitarBomb\0".to_vec();
        let ins_body = [
            &chunk(b"insh", &insh)[..],
            &list(b"lrgn", &list(b"rgn ", &rgn_body))[..],
            &list(b"INFO", &chunk(b"INAM", &name))[..],
        ]
        .concat();
        let lins = list(b"lins", &list(b"ins ", &ins_body));
        // Wave pool: one wave at cue 0 (offset 0 into the wvpl data).
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&1u16.to_le_bytes()); // PCM
        fmt.extend_from_slice(&1u16.to_le_bytes()); // mono
        fmt.extend_from_slice(&22050u32.to_le_bytes());
        fmt.extend_from_slice(&(22050 * 2u32).to_le_bytes());
        fmt.extend_from_slice(&2u16.to_le_bytes()); // block align
        fmt.extend_from_slice(&16u16.to_le_bytes()); // bits
        let wave_body = [
            &chunk(b"fmt ", &fmt)[..],
            &chunk(b"data", &[0x11, 0x22, 0x33, 0x44])[..],
        ]
        .concat();
        let wave = list(b"wave", &wave_body);
        let wvpl = list(b"wvpl", &wave);
        let mut ptbl_body = Vec::new();
        ptbl_body.extend_from_slice(&8u32.to_le_bytes()); // cbSize
        ptbl_body.extend_from_slice(&1u32.to_le_bytes()); // cCues
        ptbl_body.extend_from_slice(&0u32.to_le_bytes()); // cue[0]
        let body = [&lins[..], &chunk(b"ptbl", &ptbl_body)[..], &wvpl[..]].concat();
        let mut data = b"RIFF    DLS ".to_vec();
        data.extend_from_slice(&body);
        let size = (data.len() - 8) as u32;
        data[4..8].copy_from_slice(&size.to_le_bytes());
        data
    }

    #[test]
    fn dls_doc_exposes_instruments_regions_and_waves() {
        // A `RIFF DLS ` doc carries its `lins`/`wvpl` contents for the
        // collection's GetInstrument and a future synth path.
        let data = dls_fixture();
        let doc = parse_doc(&data);
        assert_eq!(doc.instruments.len(), 1);
        assert_eq!(doc.instruments[0].bank, 1);
        assert_eq!(doc.instruments[0].program, 0x18);
        assert_eq!(doc.instruments[0].name, "GuitarBomb");
        assert_eq!(doc.instruments[0].regions.len(), 1);
        assert_eq!(doc.instruments[0].regions[0].key_hi, 0x7f);
        assert_eq!(doc.instruments[0].regions[0].unity_note, 60);
        assert_eq!(doc.instruments[0].regions[0].art.len(), 3);
        assert_eq!(doc.instruments[0].regions[0].art[0].dst, 0x0209);
        assert_eq!(doc.instruments[0].regions[0].art[0].scale, -78643200);
        assert_eq!(doc.waves.len(), 1);
        assert_eq!(doc.waves[0].rate, 22050);
        assert_eq!(doc.waves[0].data_len, 4);
        assert_eq!(
            &doc.data[doc.waves[0].data_off..][..4],
            &[0x11, 0x22, 0x33, 0x44]
        );
    }

    #[test]
    fn collection_get_instrument_resolves_band_patch() {
        // A collection doc loaded under a collection object answers
        // GetInstrument for the MM2-style `(bank << 8) | program` patch
        // the band's `bins` chunks carry (0x118 -> bank 1, program 0x18).
        let mut ctx = context();
        test_heap();
        const PPV: u32 = 0x3000;
        const RIID: u32 = 0x3800;
        const OUT: u32 = 0x3900;

        write_guid(&mut ctx, RIID, &IID_IDirectMusicCollection);
        assert_eq!(collection::create(&mut ctx, RIID, PPV), S_OK);
        let coll = ctx.memory.read::<u32>(PPV);
        docs().insert(doc_of(&ctx, coll), parse_doc(&dls_fixture()));

        call_raw(
            &mut ctx,
            collection::GetInstrument_stub,
            &[coll, 0x118, OUT],
        );
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        let inst = ctx.memory.read::<u32>(OUT);
        assert_ne!(inst, 0);
        call_raw(&mut ctx, instrument::GetPatch_stub, &[inst, OUT + 4]);
        assert_eq!(ctx.memory.read::<u32>(OUT + 4), 0x118);

        // An unlisted patch gets DMUS_E_INVALIDPATCH.
        call_raw(
            &mut ctx,
            collection::GetInstrument_stub,
            &[coll, 0x777, OUT],
        );
        assert_ne!(ctx.cpu.regs.eax, S_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);

        // EnumInstrument reports patch and name for index 0, S_FALSE past it.
        call_raw(
            &mut ctx,
            collection::EnumInstrument_stub,
            &[coll, 0, OUT, 0x3a00, 32],
        );
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0x118);
        assert_eq!(ctx.memory.read::<u16>(0x3a00), 'G' as u16);
        call_raw(
            &mut ctx,
            collection::EnumInstrument_stub,
            &[coll, 1, OUT, 0x3a00, 32],
        );
        assert_eq!(ctx.cpu.regs.eax, S_FALSE);
    }

    #[test]
    fn articulation_resolves_connection_units() {
        // The fixture region's art1 block: 0.5 s release, 50% sustain,
        // -10% pan — each 16.16 unit converts to its natural value.
        let doc = parse_doc(&dls_fixture());
        let inst = &doc.instruments[0];
        let art = articulation(inst, &inst.regions[0]);
        assert!((art.release - 0.5).abs() < 0.001, "release {}", art.release);
        assert!((art.sustain - 0.5).abs() < 0.001, "sustain {}", art.sustain);
        assert!((art.pan.unwrap() + 0.1).abs() < 0.001, "pan {:?}", art.pan);
        // No LFO or EG2 connections shipped in the fixture.
        assert_eq!(art.lfo_freq, None);
        assert_eq!(art.eg2_pitch, 0.0);
    }

    #[test]
    fn envelope_decays_to_sustain_then_releases() {
        // 10 ms attack, 100 ms decay to 50%, 50 ms release.
        let mut eg = Eg::new(0.010, 0.100, 0.5, 0.050);
        // Attack climbs to the peak over ~441 frames.
        let mut n = 0;
        while eg.stage == 0 {
            assert!(eg.step());
            n += 1;
            assert!(n < 1000, "attack should end");
        }
        assert_eq!(eg.level, 1.0);
        // Decay ramps 1.0 -> 0.5 over ~4410 frames.
        while eg.stage == 1 {
            assert!(eg.step());
        }
        assert_eq!(eg.level, 0.5);
        // Sustain holds until note-off.
        assert!(eg.step());
        assert_eq!(eg.level, 0.5);
        eg.release();
        n = 0;
        while eg.step() {
            n += 1;
            assert!(n < 5000, "release should close");
        }
        // 50 ms at 44.1 kHz is ~2205 frames from level 0.5.
        assert!((2000..2400).contains(&n), "release frames {n}");
        assert_eq!(eg.level, 0.0);
        assert!(!eg.step());
    }

    /// A `Playing` shell for tests that only need the bookkeeping fields.
    fn empty_playing(seg: u32) -> Playing {
        Playing {
            seg,
            sty: 0,
            chord_doc: 0,
            port: 0,
            tempo: 120.0,
            motif: None,
            elapsed: 0,
            pos: 0,
            loop_frames: 0,
            loop_start: 0,
            loop_end: 0,
            seg_end: 0,
            repeats: 0,
            secondary: false,
            start_delay: 0,
            laps: 0,
            passes: 0,
            events: Vec::new(),
            next: 0,
            curves: Vec::new(),
            next_curve: 0,
            voices: Vec::new(),
            chan: BTreeMap::new(),
        }
    }

    #[test]
    fn close_down_stops_all_playing_segments() {
        // CloseDown is the documented "stop everything" call: it drains
        // every playing segment even when no Stop ran first.
        let mut ctx = context();
        ctx.cpu.regs.esp = 0x8000;
        ctx.memory.write::<u32>(0x8000, 0x1234); // return address
        ctx.memory.write::<u32>(0x8004, 0xc0ffee); // this
        PLAYING
            .lock()
            .unwrap()
            .extend([empty_playing(0x11), empty_playing(0x22)]);
        performance::CloseDown_stub(&mut ctx);
        assert!(PLAYING.lock().unwrap().is_empty());
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        assert_eq!(ctx.cpu.regs.esp, 0x8008);
    }

    /// Build a minimal `RIFF DMST`: `styh` tempo + one `LIST part` with a
    /// `prth` id and one `note` record, and one `LIST pttn` referencing it.
    fn dmst_fixture(part_id: &GUID) -> Vec<u8> {
        fn chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut c = tag.to_vec();
            c.extend_from_slice(&(body.len() as u32).to_le_bytes());
            c.extend_from_slice(body);
            if body.len() % 2 == 1 {
                c.push(0);
            }
            c
        }
        fn list(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut inner = tag.to_vec();
            inner.extend_from_slice(body);
            chunk(b"LIST", &inner)
        }
        let mut styh = vec![4u8, 4, 2, 0];
        styh.extend_from_slice(&112.0f64.to_le_bytes());
        // prth: 4-byte timesig + 32 variation dwords + GUID + measures+flags.
        let mut prth = vec![4u8, 4, 2, 0];
        prth.extend_from_slice(&[0x3f; 128]);
        let guid = [
            part_id.data1.to_le_bytes().as_slice(),
            part_id.data2.to_le_bytes().as_slice(),
            part_id.data3.to_le_bytes().as_slice(),
            part_id.data4.as_slice(),
        ]
        .concat();
        prth.extend_from_slice(&guid);
        prth.extend_from_slice(&1u16.to_le_bytes()); // wNbrMeasures
        prth.extend_from_slice(&[0x0e, 127, 0, 0]); // playmode/invert bounds/priority
        prth.extend_from_slice(&[0; 3]); // pad
        prth.extend_from_slice(&0u32.to_le_bytes()); // dwFlags
        // note: u32 rec size + DMUS_IO_STYLENOTE(22): one hit at grid 0.
        let mut note = 22u32.to_le_bytes().to_vec();
        note.extend_from_slice(&0i32.to_le_bytes()); // mtGridStart
        note.extend_from_slice(&0xffff_ffffu32.to_le_bytes()); // dwVariation
        note.extend_from_slice(&0x80i32.to_le_bytes()); // mtDuration
        note.extend_from_slice(&0i16.to_le_bytes()); // nTimeOffset
        note.extend_from_slice(&0x3000u16.to_le_bytes()); // wMusicValue
        note.extend_from_slice(&[0x77, 0, 0, 0, 0, 0x10]); // vel + DX7 flags
        let part = list(
            b"part",
            &[&chunk(b"prth", &prth)[..], &chunk(b"note", &note)].concat(),
        );
        // pttn: ptnh(10) + pref{prfc(22)} + UNFO{UNAM}
        let mut ptnh = vec![4u8, 4, 2, 0, 1, 0x64];
        ptnh.extend_from_slice(&8u16.to_le_bytes()); // wEmbellishment
        ptnh.extend_from_slice(&1u16.to_le_bytes()); // wNbrMeasures
        let mut prfc = guid.clone();
        prfc.extend_from_slice(&[0; 6]); // wLogicalPartID + bytes
        let pref = list(b"pref", &chunk(b"prfc", &prfc));
        let mut unam = Vec::new();
        for u in "pat".encode_utf16().chain([0]) {
            unam.extend_from_slice(&u.to_le_bytes());
        }
        let pttn = list(
            b"pttn",
            &[
                &chunk(b"ptnh", &ptnh)[..],
                &list(b"UNFO", &chunk(b"UNAM", &unam))[..],
                &pref[..],
            ]
            .concat(),
        );
        let body = [&chunk(b"styh", &styh)[..], &part[..], &pttn[..]].concat();
        let mut data = b"RIFF    DMST".to_vec();
        data.extend_from_slice(&body);
        let size = (data.len() - 8) as u32;
        data[4..8].copy_from_slice(&size.to_le_bytes());
        data
    }

    #[test]
    fn dmst_doc_exposes_parts_patterns_and_tempo() {
        // A `RIFF DMST` doc carries parts/patterns/tempo for the sequencer.
        let part_id = GUID::new(0x1234, 0x5678, 0x9abc, [1, 2, 3, 4, 5, 6, 7, 8]);
        let doc = parse_doc(&dmst_fixture(&part_id));
        assert_eq!(doc.tempo, 112.0);
        assert_eq!(doc.parts.len(), 1);
        assert_eq!(doc.parts[0].id, part_id);
        assert_eq!(doc.parts[0].measures, 1);
        assert_eq!(doc.parts[0].notes.len(), 1);
        let n = &doc.parts[0].notes[0];
        assert_eq!(n.grid_start, 0);
        assert_eq!(n.duration, 0x80);
        assert_eq!(n.music_value, 0x3000);
        assert_eq!(n.velocity, 0x77);
        assert_eq!(n.playmode, 0x10);
        assert_eq!(doc.parts[0].playmode, 0x0e);
        assert_eq!(doc.patterns.len(), 1);
        assert_eq!(doc.patterns[0].name, "pat");
        assert_eq!(doc.patterns[0].measures, 1);
        assert_eq!(doc.patterns[0].embellishment, 8);
        assert_eq!(doc.patterns[0].parts[0].part_id, part_id);
    }

    #[test]
    fn playing_segment_mixes_style_notes_through_the_port() {
        // build_playing schedules a style pattern's notes; mix_frames
        // renders them through the port's downloaded instrument waves.
        let coll = 0xC0FFEE;
        docs().insert(coll, parse_doc(&dls_fixture()));
        let port = 0xBEEF;
        port_download(port, 0x118, coll, 0);
        let part_id = GUID::new(0x1234, 0x5678, 0x9abc, [1, 2, 3, 4, 5, 6, 7, 8]);
        let sty = parse_doc(&dmst_fixture(&part_id));
        let seg = build_playing(
            0x55,
            port,
            120.0,
            0x77,
            &sty,
            0x55,
            &[],
            &[],
            (0, 0),
            None,
            u32::MAX,
            (0, 0, 0, 0),
        )
        .expect("a pattern with events");
        assert!(!seg.events.is_empty());
        assert!(seg.loop_frames > 0);
        // wMusicValue 0x3000 (octave 3, chord tone 0) vs the default C
        // major chord resolves to MIDI 36 (C3).
        assert_eq!(seg.events[0].pitch, 36);
        let mut playing = PLAYING.lock().unwrap();
        playing.clear();
        playing.push(seg);
        drop(playing);
        let mut mixed = [(0f32, 0f32); 512];
        mix_frames(&mut mixed);
        assert!(
            mixed.iter().any(|s| s.0 != 0.0 || s.1 != 0.0),
            "expected the scheduled note to produce samples"
        );
        PLAYING.lock().unwrap().clear();
    }

    /// A `LIST cord` body holding one `crdb` record: an M7 chord
    /// (`bigair.sgt`'s shape — major triad + major-7th over a two-octave
    /// major scale) with `levels` 1/2/4/8 subchords.
    fn cord_fixture() -> Vec<u8> {
        let mut crdb = 40u32.to_le_bytes().to_vec(); // cbChord
        let mut name = Vec::new();
        for u in "M7".encode_utf16() {
            name.extend_from_slice(&u.to_le_bytes());
        }
        name.resize(32, 0);
        crdb.extend_from_slice(&name); // wszName[16]
        crdb.extend_from_slice(&0i32.to_le_bytes()); // mtTime
        crdb.extend_from_slice(&0u16.to_le_bytes()); // wMeasure
        crdb.extend_from_slice(&[0, 0]); // bBeat, bFlags
        crdb.extend_from_slice(&4u32.to_le_bytes()); // nSubChords
        crdb.extend_from_slice(&20u32.to_le_bytes()); // cbSubChord
        for level in [1u32, 2, 4, 8] {
            crdb.extend_from_slice(&0x891u32.to_le_bytes()); // dwChordPattern
            crdb.extend_from_slice(&0x00ab_5ab5u32.to_le_bytes()); // dwScalePattern
            crdb.extend_from_slice(&0x00ff_ffffu32.to_le_bytes()); // dwInversionPoints
            crdb.extend_from_slice(&level.to_le_bytes()); // dwLevels
            crdb.extend_from_slice(&[0, 0, 0, 0]); // roots + pad
        }
        let mut cord = b"LIST    cord".to_vec();
        cord.extend_from_slice(b"crdh\x04\x00\x00\x00");
        cord.extend_from_slice(&0x00ab_5ab5u32.to_le_bytes());
        cord.extend_from_slice(b"crdb");
        cord.extend_from_slice(&(crdb.len() as u32).to_le_bytes());
        cord.extend_from_slice(&crdb);
        let n = cord.len() as u32 - 8;
        cord[4..8].copy_from_slice(&n.to_le_bytes());
        cord
    }

    #[test]
    fn chord_track_parses_crdb_subchords() {
        // The crdb record unpacks into a chord with its subchord array —
        // the shapes the style notes resolve against.
        let mut doc = Doc::default();
        let cord = cord_fixture();
        parse_chord_track(&mut doc, &cord, 0, cord.len());
        assert_eq!(doc.chords.len(), 1);
        let chord = &doc.chords[0];
        assert_eq!(chord.name, "M7");
        assert_eq!(chord.time, 0);
        assert_eq!(chord.subs.len(), 4);
        assert_eq!(chord.subs[0].chord_pat, 0x891);
        assert_eq!(chord.subs[0].scale_pat, 0x00ab_5ab5);
        assert_eq!(chord.subs[0].levels, 1);
        // Level 1 selects the second subchord.
        let sub = active_subchord(&doc.chords, 0, 1);
        assert_eq!(sub.levels, 2);
        // Level 0 merges the first (and only level-0) subchord.
        let sub = active_subchord(&doc.chords, 0, 0);
        assert_eq!(sub.chord_pat, 0x891);
    }

    #[test]
    fn music_value_pitch_resolves_chord_relative_notes() {
        // The packed nibbles are [octave][chord pos][scale pos][accidental]
        // against the active subchord's scale pattern.
        let maj7 = SegSubChord {
            chord_pat: 0x891,
            scale_pat: 0x00ab_5ab5,
            inversion_pts: 0x00ff_ffff,
            levels: 1,
            chord_root: 0,
            scale_root: 0,
        };
        // 0x5210: octave 5, chord tone 2 (the fifth), scale offset 1 — the
        // SDK's own example resolves to the sixth (A4 = 69).
        assert_eq!(music_value_pitch(0x5210, 0x0e, &maj7), Some(69));
        // Chord tones land on their own scale degrees.
        assert_eq!(music_value_pitch(0x5200, 0x0e, &maj7), Some(67));
        assert_eq!(music_value_pitch(0x3000, 0x0e, &maj7), Some(36));
        // Accidental nibbles are signed: 0x...f is -1.
        assert_eq!(music_value_pitch(0x520f, 0x0e, &maj7), Some(66));
        // Past the chord's top tone ALWAYSPLAY falls back to melodic:
        // degree = 2*chord_pos + scale_pos.
        assert_eq!(music_value_pitch(0x2400, 0x0e, &maj7), Some(38)); // deg 8 -> D3
        // A pure chord mode drops a note pitched above the chord.
        assert_eq!(music_value_pitch(0x2400, 0x0a, &maj7), None);
        // Transposing the chord root moves the resolved pitch: the fifth
        // of a G chord in the C scale is D5.
        let g7 = SegSubChord {
            chord_pat: 0x891,
            scale_pat: 0x00ab_5ab5,
            inversion_pts: 0x00ff_ffff,
            levels: 1,
            chord_root: 7,
            scale_root: 0,
        };
        assert_eq!(music_value_pitch(0x5200, 0x0e, &g7), Some(74)); // D5
        // Fixed modes treat the value as a raw MIDI note.
        assert_eq!(music_value_pitch(60, 0, &maj7), Some(60));
        assert_eq!(music_value_pitch(60, PM_CHORD_ROOT, &g7), Some(67));
    }

    #[test]
    fn no_chord_track_falls_back_to_c_major() {
        // With no chord track the performance resolves against its default
        // chord — a C major triad in a C major scale.
        let sub = active_subchord(&[], 0, 0);
        assert_eq!(music_value_pitch(0x5210, 0x0e, &sub), Some(69));
    }

    #[test]
    fn inversion_bounds_fold_out_of_range_notes_by_octaves() {
        // bInvertUpper/bInvertLower bound a part's no-inversion zone: a
        // note above the upper bound folds down by octaves when the
        // subchord's inversion-point mask allows a crossing.
        let sub = SegSubChord {
            inversion_pts: 0x00ff_ffff,
            ..DEFAULT_SUBCHORD.clone()
        };
        // Full-range bounds never move a note.
        assert_eq!(inversion_fold(96, 0, 127, &sub), 96);
        // GrooverStyle.sty's one bounded part: [44, 56]. A note at 44
        // (its only note resolves there) is already inside.
        assert_eq!(inversion_fold(44, 44, 56, &sub), 44);
        // 68 is above 56: fold down once to 56.
        assert_eq!(inversion_fold(68, 44, 56, &sub), 56);
        // 30 is below 44: folds up twice (30 -> 42 -> 54 inside).
        assert_eq!(inversion_fold(30, 44, 56, &sub), 54);
        // 80 folds down two octaves into the window.
        assert_eq!(inversion_fold(80, 44, 56, &sub), 56);
        // A window narrower than an octave can hold no octave-relative
        // landing: 67 mod 12 never lands inside [44, 54], so the note
        // plays as resolved.
        assert_eq!(inversion_fold(67, 44, 54, &sub), 67);
        // No allowed inversion point between the bound and the note: the
        // zone expands and the note plays as resolved.
        let gated = SegSubChord {
            inversion_pts: 0,
            ..DEFAULT_SUBCHORD.clone()
        };
        assert_eq!(inversion_fold(68, 44, 56, &gated), 68);
    }

    #[test]
    fn variation_mask_selects_one_variation_per_lap() {
        // A note plays only when the part's selected variation covers its
        // dwVariation bits; sequential mode starts at variation 1 and steps
        // each lap; all-ones notes belong to every variation.
        let note = |v: u32| StyNote {
            grid_start: 0,
            variation: v,
            duration: 4,
            time_offset: 0,
            music_value: 0x3000,
            velocity: 100,
            playmode: 0x0e,
        };
        let part = StyPart {
            id: GUID::new(1, 2, 3, [4; 8]),
            measures: 1,
            beats: 4,
            grids_per_beat: 2,
            playmode: 0x0e,
            invert_upper: 127,
            invert_lower: 0,
            notes: vec![note(1), note(2), note(u32::MAX)],
            curves: Vec::new(),
        };
        // Sequential: lap 0 -> variation 1, lap 1 -> variation 2, then wraps.
        assert_eq!(variation_mask(&part, 0, 0, 0), 1);
        assert_eq!(variation_mask(&part, 0, 0, 1), 2);
        assert_eq!(variation_mask(&part, 0, 0, 2), 1);
        // Random picks within the enabled set deterministically.
        for lap in 0..8 {
            let m = variation_mask(&part, 1, 7, lap);
            assert!(m == 1 || m == 2, "lap {lap} mask {m:#x}");
        }
        // A part with no per-variation notes plays everything.
        let flat = StyPart {
            notes: vec![note(u32::MAX)],
            ..part
        };
        assert_eq!(variation_mask(&flat, 0, 0, 0), u32::MAX);
    }

    #[test]
    fn style_note_offsets_and_durations_are_music_ticks() {
        // DMUS_IO_STYLENOTE's nTimeOffset and mtDuration are MUSIC_TIME
        // ticks (768 per quarter note), not grid units: at 2 grids per
        // beat a note on grid 2 with a 192-tick offset (the usual
        // 16th-note position) fires at 2*384+192 = 960 ticks and a
        // 192-tick duration is a quarter beat — not 192 grids.
        let part_id = GUID::new(1, 2, 3, [4; 8]);
        let sty = Doc {
            parts: vec![StyPart {
                id: part_id,
                measures: 1,
                beats: 4,
                grids_per_beat: 2,
                playmode: 0x0e,
                invert_upper: 127,
                invert_lower: 0,
                notes: vec![StyNote {
                    grid_start: 2,
                    variation: u32::MAX,
                    duration: 192,
                    time_offset: 192,
                    music_value: 0x3000,
                    velocity: 100,
                    playmode: 0x0e,
                }],
                curves: Vec::new(),
            }],
            ..Doc::default()
        };
        let pattern = StyPattern {
            name: "p".into(),
            measures: 1,
            embellishment: 0,
            groove_bottom: 0,
            groove_top: 255,
            measure_grids: 8,
            grids_per_beat: 2,
            motif: false,
            parts: vec![StyPartRef {
                part_id,
                pchannel: 0,
                lock: 0,
                level: 0,
                variation_mode: 0,
            }],
        };
        let ev = pattern_events(&sty, &pattern, &[], 120.0, 0, 0, 0);
        assert_eq!(ev.len(), 1);
        // 960 ticks = 1.25 beats at 120 bpm = 0.625 s = 27562 frames.
        assert_eq!(ev[0].frame, 27562);
        // 192 ticks = 0.25 beats at 120 bpm = 0.125 s = 5512 frames.
        assert_eq!(ev[0].dur, 5512);
    }

    #[test]
    fn style_curves_parse_and_drive_channel_state() {
        // `crve` records are DX7-era DMUS_IO_STYLECURVE items (28 bytes):
        // grid position, variation mask, durations in ticks, start/end/
        // reset values, and a type/CC pair. A step emits one event; a
        // ramp emits start+end; DMUS_CURVE_RESET emits the reset value.
        let mut prth = vec![4u8, 4, 2, 0];
        prth.resize(0x9a, 0);
        prth[150] = 0x0e;
        let mut crve = 28u32.to_le_bytes().to_vec();
        let mut rec = |gs: i32,
                       var: u32,
                       dur: i32,
                       rst: i32,
                       st: i16,
                       en: i16,
                       rv: i16,
                       ty: u8,
                       cc: u8,
                       fl: u8| {
            crve.extend_from_slice(&gs.to_le_bytes()); // mtGridStart
            crve.extend_from_slice(&var.to_le_bytes()); // dwVariation
            crve.extend_from_slice(&dur.to_le_bytes()); // mtDuration
            crve.extend_from_slice(&rst.to_le_bytes()); // mtResetDuration
            crve.extend_from_slice(&0i16.to_le_bytes()); // nTimeOffset
            crve.extend_from_slice(&st.to_le_bytes()); // nStartValue
            crve.extend_from_slice(&en.to_le_bytes()); // nEndValue
            crve.extend_from_slice(&rv.to_le_bytes()); // nResetValue
            crve.extend_from_slice(&[ty, 1, cc, fl]); // type/shape/cc/flags
        };
        rec(0, 1, 1, 0, 120, 120, 0, 4, 7, 0); // step: vol=120
        rec(8, 1, 192, 0, 0, 127, 0, 4, 10, 0); // ramp: pan 0->127
        rec(4, 2, 1, 96, 7000, 7000, 8192, 3, 0, 1); // bend + reset (var 2)
        // parse_part sees the chunk list following the `part` list tag.
        let mut data = vec![0u8; 8];
        let mut push = |tag: &[u8; 4], body: &[u8]| {
            data.extend_from_slice(tag);
            data.extend_from_slice(&(body.len() as u32).to_le_bytes());
            data.extend_from_slice(body);
        };
        // A variation-1 note in the part makes variation 1 the lap-0 pick.
        let mut note = 22u32.to_le_bytes().to_vec();
        note.extend_from_slice(&0i32.to_le_bytes());
        note.extend_from_slice(&1u32.to_le_bytes());
        note.extend_from_slice(&0x80i32.to_le_bytes());
        note.extend_from_slice(&0i16.to_le_bytes());
        note.extend_from_slice(&0x3000u16.to_le_bytes());
        note.extend_from_slice(&[0x77, 0, 0, 0, 0, 0x0e]);
        push(b"prth", &prth);
        push(b"note", &note);
        push(b"crve", &crve);
        let part = parse_part(&data, 8, data.len());
        assert_eq!(part.curves.len(), 3);
        assert_eq!(part.curves[2].reset, 8192);
        assert_eq!(part.curves[2].flags, 1);

        let pattern = StyPattern {
            name: "p".into(),
            measures: 1,
            embellishment: 0,
            groove_bottom: 0,
            groove_top: 255,
            measure_grids: 8,
            grids_per_beat: 2,
            motif: false,
            parts: vec![StyPartRef {
                part_id: part.id,
                pchannel: 0,
                lock: 0,
                level: 0,
                variation_mode: 0,
            }],
        };
        let sty = Doc {
            parts: vec![part],
            ..Doc::default()
        };
        // Lap 0 picks variation 1: the var-2 bend stays silent.
        let cv = pattern_curves(&sty, &pattern, 120.0, 0, 0);
        assert_eq!(cv.len(), 3); // vol step + pan ramp start/end
        assert_eq!(cv[0].value, 120);
        assert_eq!(cv[1].value, 0);
        assert_eq!(cv[2].value, 127);
        // 192-tick ramp at 120 bpm = 0.125 s = 5512 frames.
        assert_eq!(cv[2].frame - cv[1].frame, 5512);

        // apply_curve stores the state and resteers sounding voices.
        let mut seg = Playing {
            seg: 0,
            sty: 0,
            chord_doc: 0,
            port: 0,
            tempo: 120.0,
            motif: None,
            elapsed: 0,
            pos: 0,
            loop_frames: 0,
            loop_start: 0,
            loop_end: 0,
            seg_end: 0,
            repeats: 0,
            secondary: false,
            start_delay: 0,
            laps: 0,
            passes: 0,
            events: Vec::new(),
            next: 0,
            curves: Vec::new(),
            next_curve: 0,
            voices: vec![Voice {
                doc: 0,
                wave: 0,
                pos: 0.0,
                step: 0.5,
                base_step: 0.5,
                bend: 1.0,
                hold: 100,
                done: false,
                vel_gain: 0.3,
                vol_gain: 1.0,
                pan_center: 0.5,
                pan: 0.5,
                pchannel: 0,
                eg1: Eg::new(0.0, 0.0, 1.0, 0.0),
                eg2: None,
                eg2_pitch: 0.0,
                lfo_inc: 0.0,
                lfo_phase: 0.0,
                lfo_delay: 0,
                lfo_pitch: 0.0,
                lfo_pitch_cc1: 0.0,
                lfo_gain: 0.0,
                lfo_gain_cc1: 0.0,
                cc1: 0,
            }],
            chan: BTreeMap::new(),
        };
        apply_curve(
            &mut seg,
            &CurveEvent {
                frame: 0,
                pchannel: 0,
                etype: 4,
                cc: 7,
                value: 64,
            },
        );
        assert!((seg.voices[0].vol_gain - 64.0 / 127.0).abs() < 1e-6);
        apply_curve(
            &mut seg,
            &CurveEvent {
                frame: 0,
                pchannel: 0,
                etype: 3,
                cc: 0,
                value: 16383,
            },
        );
        assert!(seg.voices[0].step > 0.5, "bend up raises the step");
        // A full-left pan silences the right channel.
        apply_curve(
            &mut seg,
            &CurveEvent {
                frame: 0,
                pchannel: 0,
                etype: 4,
                cc: 10,
                value: 0,
            },
        );
        assert_eq!(seg.voices[0].pan, 0.0);
    }

    #[test]
    fn segment_loop_range_rewinds_the_cursor() {
        // segh mtLoopStart/mtLoopEnd bound the looping range: the
        // cursor crossing loop_end jumps back to loop_start while a
        // repeat remains, and mtPlayStart offsets the start.
        let part_id = GUID::new(0x1234, 0x5678, 0x9abc, [1, 2, 3, 4, 5, 6, 7, 8]);
        let sty = parse_doc(&dmst_fixture(&part_id));
        // 120 bpm: a tick is 44100/1536 s. Play at 768, loop
        // [12288, 24576), end at 24576.
        let seg = build_playing(
            0x55,
            0,
            120.0,
            0x77,
            &sty,
            0x55,
            &[],
            &[],
            (0, 0),
            None,
            u32::MAX,
            (768, 12288, 24576, 24576),
        )
        .expect("a pattern with events");
        // 768 ticks = 1 beat = 0.5 s = 22050 frames in; the fixture
        // pattern is one 4-beat measure = 88200 frames, so pos = 22050.
        assert_eq!(seg.elapsed, 22050);
        assert_eq!(seg.pos, 22050);
        assert_eq!(seg.loop_start, 352800);
        assert_eq!(seg.loop_end, 705600);
        // Park the cursor just before loop_end and run one chunk.
        let mut seg = seg;
        seg.elapsed = 705600 - 100;
        seg.pos = seg.elapsed % seg.loop_frames;
        let mut playing = PLAYING.lock().unwrap();
        playing.clear();
        playing.push(seg);
        drop(playing);
        let mut mixed = [(0f32, 0f32); 512];
        mix_frames(&mut mixed);
        {
            let segs = PLAYING.lock().unwrap();
            let seg = &segs[0];
            assert_eq!(seg.passes, 1);
            // The cursor rewound to loop_start + the ~512-frame
            // overshoot.
            let elapsed = seg.elapsed;
            assert!((352800..353500).contains(&elapsed), "elapsed {elapsed}");
        }
        PLAYING.lock().unwrap().clear();
    }

    #[test]
    fn beat_flag_delays_segment_to_the_next_beat() {
        // At 120 bpm a beat is 768 ticks = 22050 output frames. A
        // reference mid-beat delays the new segment to the boundary.
        let mut reference = empty_playing(0x11);
        reference.elapsed = 22050 + 1000; // half a beat past the beat
        assert_eq!(beat_delay(&reference), 21050);
        // Exactly on a beat resolves forward to the next one.
        reference.elapsed = 22050;
        assert_eq!(beat_delay(&reference), 22050);

        // mix_frames holds the delayed segment silent: the cursor and
        // events only advance by the post-delay span of each chunk.
        let mut seg = empty_playing(0x22);
        seg.start_delay = 1000;
        seg.loop_frames = 1_000_000; // keep the entry after the event fires
        seg.events.push(Event {
            frame: 0,
            dur: 100,
            pitch: 60,
            vel: 100,
            pchannel: 0,
        });
        {
            let mut playing = PLAYING.lock().unwrap();
            playing.clear();
            playing.push(seg);
        }
        let mut mixed = [(0f32, 0f32); 512];
        mix_frames(&mut mixed);
        {
            let segs = PLAYING.lock().unwrap();
            assert_eq!(segs[0].start_delay, 488);
            assert_eq!(segs[0].pos, 0);
            assert_eq!(segs[0].next, 0);
        }
        mix_frames(&mut mixed);
        {
            let segs = PLAYING.lock().unwrap();
            assert_eq!(segs[0].start_delay, 0);
            assert_eq!(segs[0].pos, 24);
            // The frame-0 event fired within the active span.
            assert_eq!(segs[0].next, 1);
        }
        PLAYING.lock().unwrap().clear();
    }

    /// Wrap `DMTK` track bodies into a `RIFF DMSG > LIST trkl` document.
    fn dmsg_with_tracks(tracks: &[&[u8]]) -> Vec<u8> {
        let mut trkl = b"trkl".to_vec();
        for t in tracks {
            let mut chunk = b"RIFF    ".to_vec();
            chunk.extend_from_slice(t);
            let n = chunk.len() as u32 - 8;
            chunk[4..8].copy_from_slice(&n.to_le_bytes());
            trkl.extend_from_slice(&chunk);
        }
        let mut body = b"DMSG".to_vec();
        body.extend_from_slice(b"LIST    ");
        let n = trkl.len() as u32;
        let at = body.len() - 4;
        body[at..at + 4].copy_from_slice(&n.to_le_bytes());
        body.extend_from_slice(&trkl);
        let mut data = b"RIFF    ".to_vec();
        data.extend_from_slice(&body);
        let n = data.len() as u32 - 8;
        data[4..8].copy_from_slice(&n.to_le_bytes());
        data
    }

    #[test]
    fn command_track_parses_groove_levels() {
        // A `cmnd` chunk in a `DMTK` is a u32 record size followed by
        // DMUS_IO_COMMAND records; the groove commands land in
        // doc.commands in mtTime order.
        let mut t = b"DMTK".to_vec();
        t.extend_from_slice(b"trkh\x20\x00\x00\x00");
        t.extend_from_slice(&[0; 32]);
        let mut cmnd = 12u32.to_le_bytes().to_vec(); // cbCmd
        for (time, groove) in [(1536i32, 5u8), (0, 1)] {
            cmnd.extend_from_slice(&time.to_le_bytes()); // mtTime
            cmnd.extend_from_slice(&0u16.to_le_bytes()); // wMeasure
            cmnd.extend_from_slice(&[0, 0, groove, 0, 0, 0]); // beat/cmd/groove/range/repeat/pad
        }
        t.extend_from_slice(b"cmnd");
        t.extend_from_slice(&(cmnd.len() as u32).to_le_bytes());
        t.extend_from_slice(&cmnd);
        let doc = parse_doc(&dmsg_with_tracks(&[&t]));
        assert_eq!(doc.commands.len(), 2);
        assert_eq!(doc.commands[0].time, 0);
        assert_eq!(doc.commands[1].time, 1536);
        // groove_at picks the last command at or before the tick.
        assert_eq!(groove_at(&doc, 0), (1, 0));
        assert_eq!(groove_at(&doc, 1000), (1, 0));
        assert_eq!(groove_at(&doc, 1536), (5, 0));
        assert_eq!(groove_at(&doc, i32::MAX), (5, 0));
    }

    #[test]
    fn tempo_items_ramp_within_a_segment() {
        // A `tetr` chunk can hold several items; tempo_at picks the last
        // at or before the tick so a ramp like LondonTrans1's steps down.
        let mut t = b"DMTK".to_vec();
        t.extend_from_slice(b"trkh\x20\x00\x00\x00");
        t.extend_from_slice(&[0; 32]);
        let mut tetr = 16u32.to_le_bytes().to_vec(); // cbSize
        for (time, bpm) in [(0i32, 150.0f64), (768, 146.0)] {
            tetr.extend_from_slice(&time.to_le_bytes());
            tetr.extend_from_slice(&0u32.to_le_bytes());
            tetr.extend_from_slice(&bpm.to_le_bytes());
        }
        t.extend_from_slice(b"tetr");
        t.extend_from_slice(&(tetr.len() as u32).to_le_bytes());
        t.extend_from_slice(&tetr);
        let doc = parse_doc(&dmsg_with_tracks(&[&t]));
        assert_eq!(doc.tempo, 150.0);
        assert_eq!(tempo_at(&doc, 0), 150.0);
        assert_eq!(tempo_at(&doc, 767), 150.0);
        assert_eq!(tempo_at(&doc, 768), 146.0);
        assert_eq!(tempo_at(&doc, 9999), 146.0);
    }

    #[test]
    fn sequence_track_notes_schedule_at_their_ticks() {
        // `seqt` > `evtl` holds raw MIDI items; note-ons land in doc.seq
        // and seq_events maps the ones inside the lap's tick window to
        // lap-relative frames.
        let mut t = b"DMTK".to_vec();
        t.extend_from_slice(b"trkh\x20\x00\x00\x00");
        t.extend_from_slice(&[0; 32]);
        let mut evtl = 20u32.to_le_bytes().to_vec(); // cbSeqItem
        for (tick, pitch) in [(0i32, 60u8), (1536, 67)] {
            evtl.extend_from_slice(&tick.to_le_bytes()); // mtTime
            evtl.extend_from_slice(&96i32.to_le_bytes()); // mtDuration
            evtl.extend_from_slice(&2u32.to_le_bytes()); // dwPChannel
            evtl.extend_from_slice(&0i16.to_le_bytes()); // nOffset
            evtl.extend_from_slice(&[0x90, pitch, 0x70]); // status/b1/b2
            evtl.extend_from_slice(&[0; 3]); // pad to 20
        }
        let mut seqt = Vec::new();
        seqt.extend_from_slice(b"evtl");
        seqt.extend_from_slice(&(evtl.len() as u32).to_le_bytes());
        seqt.extend_from_slice(&evtl);
        t.extend_from_slice(b"seqt");
        t.extend_from_slice(&(seqt.len() as u32).to_le_bytes());
        t.extend_from_slice(&seqt);
        let doc = parse_doc(&dmsg_with_tracks(&[&t]));
        assert_eq!(doc.seq.len(), 2);
        assert_eq!(doc.seq[1].pitch, 67);
        assert_eq!(doc.seq[1].pchannel, 2);
        // Lap starting at tick 768 covering 3072 ticks holds only the
        // second note, at (1536-768)=768 ticks = 1 beat = 22050 frames
        // at 120 bpm / 44100 Hz.
        let ev = seq_events(&doc.seq, 768, 3072, 120.0);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].frame, 22050);
        assert_eq!(ev[0].pitch, 67);
        // 96 ticks = 1/8 beat at 120 bpm = 62.5 ms = 2756 frames.
        assert_eq!(ev[0].dur, 2756);
    }

    #[test]
    fn groove_level_selects_the_matching_pattern() {
        // Patterns carry a groove range; the command track's level picks
        // the covering normal pattern (embellishments never match).
        let mk = |name: &str, lo: u8, hi: u8| StyPattern {
            name: name.into(),
            measures: 1,
            embellishment: 0,
            groove_bottom: lo,
            groove_top: hi,
            measure_grids: 8,
            grids_per_beat: 2,
            motif: false,
            parts: Vec::new(),
        };
        let mut end = mk("ending", 0, 255);
        end.embellishment = 8;
        let sty = Doc {
            patterns: vec![mk("low", 1, 10), mk("high", 50, 100), end],
            ..Doc::default()
        };
        assert_eq!(pick_pattern(&sty, None, 5, 0, 0).unwrap().name, "low");
        assert_eq!(pick_pattern(&sty, None, 60, 0, 0).unwrap().name, "high");
        // The command's range widens the match: groove 30 with range 30
        // reaches the 50-100 pattern.
        assert_eq!(pick_pattern(&sty, None, 30, 30, 0).unwrap().name, "high");
        // A level nothing covers falls back to a normal pattern.
        assert_ne!(pick_pattern(&sty, None, 30, 0, 0).unwrap().name, "ending");
    }

    #[test]
    fn band_download_routes_instruments_to_the_port() {
        // The download path: a band doc's DLS refs resolve to a collection
        // doc and land on the perf's port keyed by pchannel.
        let mut ctx = context();
        test_heap();

        // A collection doc standing in for "DLS Collection1.dls".
        let coll_key = 0x44_0000u32;
        docs().insert(coll_key, parse_doc(&dls_fixture()));

        write_guid(&mut ctx, 0x3800, &IID_IDirectMusic);
        assert_eq!(
            create(
                &mut ctx,
                0x3800,
                0x3000,
                &[IID_IDirectMusic],
                directmusic::get_vtable
            ),
            S_OK
        );
        let dm = ctx.memory.read::<u32>(0x3000);
        call_raw(
            &mut ctx,
            directmusic::CreatePort_stub,
            &[dm, 0, 0, 0x3100, 0],
        );
        let port = ctx.memory.read::<u32>(0x3100);
        assert_ne!(port, 0);

        // The perf falls back to the last-created port.
        write_guid(&mut ctx, 0x3800, &IID_IDirectMusicPerformance);
        assert_eq!(performance::create(&mut ctx, 0x3800, 0x3200), S_OK);
        let perf = ctx.memory.read::<u32>(0x3200);

        assert_eq!(
            download_band_instrument(perf, coll_key, 0x118, 0x1e),
            Some(1)
        );
        let ports = PORT_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let st = ports.get(&port).expect("port state");
        assert_eq!(st.channels.get(&0x1e), Some(&0x118));
        assert_eq!(st.instruments, vec![(0x118, coll_key)]);
    }
}
