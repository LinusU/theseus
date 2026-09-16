//! DirectPlay/DirectPlayLobby emulation.
//!
//! The MM2 target only reaches the lobby through `CoCreateInstance`, so the
//! COM object lives here and answers the `IDirectPlayLobby3A` vtable.

use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard},
};

use runtime::{ContFn, Context};

use crate::{Ptr, ddraw::GUID, heap::Heap, kernel32};

const S_OK: u32 = 0;
const E_POINTER: u32 = 0x8000_4003;
const E_NOINTERFACE: u32 = 0x8000_4002;
const E_NOTIMPL: u32 = 0x8000_4001;
const E_FAIL: u32 = 0x8000_4005;
const E_OUTOFMEMORY: u32 = 0x8007_000E;

/// The canonical `IUnknown` IID (`00000000-0000-0000-C000-000000000046`).
pub(crate) const IID_IUnknown: GUID = GUID::new(
    0x0000_0000,
    0x0000,
    0x0000,
    [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
);

/// Legacy null `IUnknown` shortcut used elsewhere in the COM helpers.
pub(crate) const IID_NullUnknown: GUID = GUID::new(0, 0, 0, [0; 8]);

pub const IID_IDirectPlayLobby3: GUID = GUID::new(
    0x2db7_2490,
    0x652c,
    0x11d1,
    [0xa7, 0xa8, 0x00, 0x00, 0xf8, 0x03, 0xab, 0xfc],
);
pub const IID_IDirectPlayLobby3A: GUID = GUID::new(
    0x2db7_2491,
    0x652c,
    0x11d1,
    [0xa7, 0xa8, 0x00, 0x00, 0xf8, 0x03, 0xab, 0xfc],
);

pub const CLSID_DirectPlayLobby: GUID = GUID::new(
    0x2fe8_f810,
    0xb2a5,
    0x11d0,
    [0xa7, 0x87, 0x00, 0x00, 0xf8, 0x03, 0xab, 0xfc],
);

pub const CLSID_DirectPlay: GUID = GUID::new(
    0xd1eb_6d20,
    0x8923,
    0x11d0,
    [0x9d, 0x97, 0x00, 0xa0, 0xc9, 0x0a, 0x43, 0xcb],
);
pub const IID_IDirectPlay2: GUID = GUID::new(
    0x2b74_f7c0,
    0x9154,
    0x11cf,
    [0xa9, 0xcd, 0x00, 0xaa, 0x00, 0x68, 0x86, 0xe3],
);
pub const IID_IDirectPlay2A: GUID = GUID::new(
    0x9d46_0580,
    0xa822,
    0x11cf,
    [0x96, 0x0c, 0x00, 0x80, 0xc7, 0x53, 0x4e, 0x82],
);
pub const IID_IDirectPlay3: GUID = GUID::new(
    0x133e_fe40,
    0x32dc,
    0x11d0,
    [0x9c, 0xfb, 0x00, 0xa0, 0xc9, 0x0a, 0x43, 0xcb],
);
pub const IID_IDirectPlay3A: GUID = GUID::new(
    0x133e_fe41,
    0x32dc,
    0x11d0,
    [0x9c, 0xfb, 0x00, 0xa0, 0xc9, 0x0a, 0x43, 0xcb],
);
pub const IID_IDirectPlay4: GUID = GUID::new(
    0x0ab1_c530,
    0x4745,
    0x11d1,
    [0xa7, 0xa1, 0x00, 0x00, 0xf8, 0x03, 0xab, 0xfc],
);
pub const IID_IDirectPlay4A: GUID = GUID::new(
    0x0ab1_c531,
    0x4745,
    0x11d1,
    [0xa7, 0xa1, 0x00, 0x00, 0xf8, 0x03, 0xab, 0xfc],
);

pub(crate) fn read_guid(ctx: &Context, addr: u32) -> Option<GUID> {
    Ptr::<GUID>::new(addr).read(&ctx.memory)
}

pub(crate) fn init_vtable(
    ctx: &mut Context,
    heap: &mut Heap,
    base: u32,
    funcs: &[ContFn],
) -> Option<(u32, Vec<(u32, ContFn)>)> {
    let size = (funcs.len() * 4) as u32;
    let addr = heap.try_alloc(&mut ctx.memory, size)?;
    let mut blocks = Vec::with_capacity(funcs.len());
    for (i, &func) in funcs.iter().enumerate() {
        let fn_addr = base + i as u32;
        ctx.memory.write::<u32>(addr + i as u32 * 4, fn_addr);
        blocks.push((fn_addr, func));
    }
    Some((addr, blocks))
}

pub(crate) fn add_blocks(ctx: &mut Context, mut blocks: Vec<(u32, ContFn)>) {
    if blocks.is_empty() {
        return;
    }
    blocks.extend_from_slice(ctx.blocks);
    blocks.sort_by_key(|(addr, _)| *addr);
    ctx.blocks = Box::leak(blocks.into_boxed_slice());
}

/// `this` -> COM reference count for the objects this module hands out.
/// Both `IDirectPlayLobby3A` and `directplay` objects are 4-byte
/// vtable-pointer blocks on the process heap and share this map.
static OBJECTS: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

fn objects() -> MutexGuard<'static, BTreeMap<u32, u32>> {
    OBJECTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Register a freshly created interface pointer with its initial reference.
pub(crate) fn register_object(addr: u32) {
    objects().insert(addr, 1);
}

/// `IUnknown::AddRef`; 0 when `this` is not a live dplayx object.
pub(crate) fn add_ref_object(this: u32) -> u32 {
    match objects().get_mut(&this) {
        Some(refs) => {
            *refs += 1;
            *refs
        }
        None => 0,
    }
}

/// `IUnknown::Release`; returns the remaining count. The entry is removed
/// when the count reaches 0 so the caller can free the heap block.
pub(crate) fn release_object(this: u32) -> u32 {
    let mut objects = objects();
    let Some(refs) = objects.get_mut(&this) else {
        return 0;
    };
    *refs = refs.saturating_sub(1);
    let remaining = *refs;
    if remaining == 0 {
        objects.remove(&this);
    }
    remaining
}

pub mod IDirectPlayLobby3A {
    use super::*;

    pub const VTABLE_ENTRIES: [&str; 19] = [
        "QueryInterface",
        "AddRef",
        "Release",
        "Connect",
        "CreateAddress",
        "EnumAddress",
        "EnumAddressTypes",
        "EnumLocalApplications",
        "GetConnectionSettings",
        "ReceiveLobbyMessage",
        "RunApplication",
        "SendLobbyMessage",
        "SetConnectionSettings",
        "SetLobbyMessageEvent",
        "CreateCompoundAddress",
        "ConnectEx",
        "RegisterApplication",
        "UnregisterApplication",
        "WaitForConnectionSettings",
    ];

    pub const VTABLE_FUNCS: [ContFn; 19] = [
        QueryInterface_stdcall,
        AddRef_stdcall,
        Release_stdcall,
        Connect_stdcall,
        CreateAddress_stdcall,
        EnumAddress_stdcall,
        EnumAddressTypes_stdcall,
        EnumLocalApplications_stdcall,
        GetConnectionSettings_stdcall,
        ReceiveLobbyMessage_stdcall,
        RunApplication_stdcall,
        SendLobbyMessage_stdcall,
        SetConnectionSettings_stdcall,
        SetLobbyMessageEvent_stdcall,
        CreateCompoundAddress_stdcall,
        ConnectEx_stdcall,
        RegisterApplication_stdcall,
        UnregisterApplication_stdcall,
        WaitForConnectionSettings_stdcall,
    ];

    pub static mut VTABLE: u32 = 0;

    /// # Safety
    /// Must be called once before any DirectPlay interface methods are invoked.
    pub unsafe fn init_vtables(ctx: &mut Context) {
        if unsafe { VTABLE } == 0 {
            let mut kernel32 = kernel32::lock();
            let Some((addr, blocks)) =
                init_vtable(ctx, &mut kernel32.process_heap, 0xfafd_1000, &VTABLE_FUNCS)
            else {
                return;
            };
            unsafe { VTABLE = addr };
            drop(kernel32);
            add_blocks(ctx, blocks);
            log::debug!("IDirectPlayLobby3A vtable allocated at {addr:#x}");
        }
    }

    pub fn new(ctx: &mut Context, heap: &mut Heap) -> Option<u32> {
        if unsafe { VTABLE } == 0 {
            return None;
        }
        let addr = heap.try_alloc(&mut ctx.memory, 4)?;
        ctx.memory.write(addr, unsafe { VTABLE });
        Some(addr)
    }

    pub fn create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return E_POINTER;
        }
        if riid == 0 {
            ctx.memory.write::<u32>(ppv, 0);
            return E_POINTER;
        }
        let iid = match read_guid(ctx, riid) {
            Some(iid) => iid,
            None => {
                ctx.memory.write::<u32>(ppv, 0);
                return E_POINTER;
            }
        };
        if iid == IID_IUnknown
            || iid == IID_NullUnknown
            || iid == IID_IDirectPlayLobby3
            || iid == IID_IDirectPlayLobby3A
        {
            unsafe { init_vtables(ctx) };
            let mut kernel32 = kernel32::lock();
            let Some(addr) = new(ctx, &mut kernel32.process_heap) else {
                return E_OUTOFMEMORY;
            };
            drop(kernel32);
            register_object(addr);
            ctx.memory.write::<u32>(ppv, addr);
            S_OK
        } else {
            ctx.memory.write::<u32>(ppv, 0);
            E_NOINTERFACE
        }
    }

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return E_POINTER;
        }
        if riid == 0 {
            ctx.memory.write::<u32>(ppv, 0);
            return E_POINTER;
        }
        let iid = match read_guid(ctx, riid) {
            Some(iid) => iid,
            None => {
                ctx.memory.write::<u32>(ppv, 0);
                return E_POINTER;
            }
        };
        if iid == IID_IUnknown
            || iid == IID_NullUnknown
            || iid == IID_IDirectPlayLobby3
            || iid == IID_IDirectPlayLobby3A
        {
            ctx.memory.write::<u32>(ppv, this);
            // QueryInterface AddRefs the returned interface pointer.
            add_ref_object(this);
            S_OK
        } else {
            ctx.memory.write::<u32>(ppv, 0);
            E_NOINTERFACE
        }
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref_object(this)
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let remaining = release_object(this);
        if remaining == 0 {
            kernel32::lock().process_heap.free(&mut ctx.memory, this);
        }
        remaining
    }

    #[win32_derive::dllexport]
    pub fn Connect(
        _ctx: &mut Context,
        _this: u32,
        _dwFlags: u32,
        lplpDP2: u32,
        _pUnkOuter: u32,
    ) -> u32 {
        if lplpDP2 != 0
            && crate::Ptr::<u32>::new(lplpDP2)
                .write(&mut _ctx.memory, 0)
                .is_none()
        {
            return E_POINTER;
        }
        E_FAIL
    }

    #[win32_derive::dllexport]
    pub fn CreateAddress(
        _ctx: &mut Context,
        _this: u32,
        _lpguidSP: u32,
        _lpguidAddressType: u32,
        _lpAddress: u32,
        _dwAddressSize: u32,
        _lpAddressBuffer: u32,
        lpdwAddressBufferSize: u32,
    ) -> u32 {
        if lpdwAddressBufferSize != 0
            && crate::Ptr::<u32>::new(lpdwAddressBufferSize)
                .write(&mut _ctx.memory, 0)
                .is_none()
        {
            return E_POINTER;
        }
        E_FAIL
    }

    #[win32_derive::dllexport]
    pub fn EnumAddress(
        _ctx: &mut Context,
        _this: u32,
        _lpEnumAddressCallback: u32,
        _lpAddress: u32,
        _dwAddressSize: u32,
        _lpContext: u32,
    ) -> u32 {
        E_FAIL
    }

    #[win32_derive::dllexport]
    pub fn EnumAddressTypes(
        _ctx: &mut Context,
        _this: u32,
        _lpEnumAddressTypeCallback: u32,
        _lpguidSP: u32,
        _lpContext: u32,
        _dwFlags: u32,
    ) -> u32 {
        E_FAIL
    }

    #[win32_derive::dllexport]
    pub fn EnumLocalApplications(
        _ctx: &mut Context,
        _this: u32,
        _lpEnumLocalAppCallback: u32,
        _lpContext: u32,
        _dwFlags: u32,
    ) -> u32 {
        E_FAIL
    }

    #[win32_derive::dllexport]
    pub fn GetConnectionSettings(
        _ctx: &mut Context,
        _this: u32,
        _dwLobbyID: u32,
        _lpConnectionSettings: u32,
        lpdwSize: u32,
    ) -> u32 {
        if lpdwSize == 0 {
            return E_POINTER;
        }
        if crate::Ptr::<u32>::new(lpdwSize)
            .write(&mut _ctx.memory, 0)
            .is_none()
        {
            return E_POINTER;
        }
        E_FAIL
    }

    #[win32_derive::dllexport]
    pub fn ReceiveLobbyMessage(
        _ctx: &mut Context,
        _this: u32,
        _dwLobbyID: u32,
        _dwFlags: u32,
        lpdwMessageFlags: u32,
        _lpData: u32,
        lpdwDataSize: u32,
    ) -> u32 {
        if lpdwMessageFlags != 0
            && crate::Ptr::<u32>::new(lpdwMessageFlags)
                .write(&mut _ctx.memory, 0)
                .is_none()
        {
            return E_POINTER;
        }
        if lpdwDataSize != 0
            && crate::Ptr::<u32>::new(lpdwDataSize)
                .write(&mut _ctx.memory, 0)
                .is_none()
        {
            return E_POINTER;
        }
        E_FAIL
    }

    #[win32_derive::dllexport]
    pub fn RunApplication(
        _ctx: &mut Context,
        _this: u32,
        _dwFlags: u32,
        lpdwAppID: u32,
        _lpConn: u32,
        _hReceiveEvent: u32,
    ) -> u32 {
        if lpdwAppID != 0
            && crate::Ptr::<u32>::new(lpdwAppID)
                .write(&mut _ctx.memory, 0)
                .is_none()
        {
            return E_POINTER;
        }
        E_FAIL
    }

    #[win32_derive::dllexport]
    pub fn SendLobbyMessage(
        _ctx: &mut Context,
        _this: u32,
        _dwLobbyID: u32,
        _dwFlags: u32,
        _lpData: u32,
        _dwDataSize: u32,
    ) -> u32 {
        E_FAIL
    }

    #[win32_derive::dllexport]
    pub fn SetConnectionSettings(
        _ctx: &mut Context,
        _this: u32,
        _dwFlags: u32,
        _dwLobbyID: u32,
        _lpConn: u32,
    ) -> u32 {
        E_FAIL
    }

    #[win32_derive::dllexport]
    pub fn SetLobbyMessageEvent(
        _ctx: &mut Context,
        _this: u32,
        _dwLobbyID: u32,
        _dwFlags: u32,
        _hEvent: u32,
    ) -> u32 {
        E_FAIL
    }

    /// CreateCompoundAddress(this, lpElements, dwElementCount, lpAddress,
    /// lpdwAddressSize): serializes a DPCOMPOUNDADDRESSELEMENT array into a
    /// compound-address blob — a DPAID_TotalSize chunk then one
    /// {guidDataType, dwDataSize, data} chunk per element, matching
    /// DPL_CreateCompoundAddress. A null lpAddress or undersized buffer
    /// reports DPERR_BUFFERTOOSMALL with the required size, the size-query
    /// protocol the game relies on. This is the ANSI interface, so the wide
    /// (PhoneW/ModemW/INetW) chunk types are invalid here.
    #[win32_derive::dllexport]
    pub fn CreateCompoundAddress(
        ctx: &mut Context,
        _this: u32,
        lpElements: u32,
        dwElementCount: u32,
        lpAddress: u32,
        lpdwAddressSize: u32,
    ) -> u32 {
        use directplay::*;
        const ELEM: u32 = 24; // {GUID guidDataType; DWORD dwDataSize; LPVOID lpData}
        if lpElements == 0 || dwElementCount == 0 || dwElementCount > 64 || lpdwAddressSize == 0 {
            return DPERR_INVALIDPARAMS;
        }
        if !crate::ddraw::guest_range(ctx, lpElements, dwElementCount * ELEM)
            || !crate::ddraw::guest_range(ctx, lpdwAddressSize, 4)
        {
            return E_POINTER;
        }
        // Serialized data size per chunk type.
        let mut chunks: Vec<(u32 /*element base*/, u32 /*data size*/)> =
            Vec::with_capacity(dwElementCount as usize);
        let mut total: u32 = 24; // TotalSize chunk header + DWORD
        for i in 0..dwElementCount {
            let elem = lpElements + i * ELEM;
            let kind = ctx.memory.read::<GUID>(elem);
            let declared = ctx.memory.read::<u32>(elem + 16);
            let data_size = if kind == DPAID_SERVICEPROVIDER || kind == DPAID_LOBBYPROVIDER {
                16
            } else if kind == DPAID_PHONE || kind == DPAID_MODEM || kind == DPAID_INET {
                declared
            } else if kind == DPAID_PHONEW || kind == DPAID_MODEMW || kind == DPAID_INETW {
                return DPERR_INVALIDFLAGS;
            } else if kind == DPAID_INETPORT {
                2
            } else if kind == DPAID_COMPORT {
                20
            } else {
                continue; // unknown chunk types are skipped
            };
            let Some(t) = total.checked_add(20).and_then(|t| t.checked_add(data_size)) else {
                return DPERR_INVALIDPARAMS;
            };
            total = t;
            chunks.push((elem, data_size));
        }
        if lpAddress == 0 || ctx.memory.read::<u32>(lpdwAddressSize) < total {
            ctx.memory.write::<u32>(lpdwAddressSize, total);
            return DPERR_BUFFERTOOSMALL;
        }
        if !crate::ddraw::guest_range(ctx, lpAddress, total) {
            return E_POINTER;
        }
        ctx.memory.write::<u32>(lpdwAddressSize, total);
        ctx.memory.write::<GUID>(lpAddress, DPAID_TOTALSIZE);
        ctx.memory.write::<u32>(lpAddress + 16, 4);
        ctx.memory.write::<u32>(lpAddress + 20, total);
        let mut at = lpAddress + 24;
        for (elem, data_size) in chunks {
            let kind = ctx.memory.read::<GUID>(elem);
            let src = ctx.memory.read::<u32>(elem + 20);
            ctx.memory.write::<GUID>(at, kind);
            ctx.memory.write::<u32>(at + 16, data_size);
            let (src_lo, dst_lo) = (src as usize, at as usize + 20);
            if src_lo + data_size as usize > ctx.memory.bytes.len()
                || dst_lo + data_size as usize > ctx.memory.bytes.len()
            {
                return E_POINTER;
            }
            ctx.memory
                .bytes
                .copy_within(src_lo..src_lo + data_size as usize, dst_lo);
            at += 20 + data_size;
        }
        DP_OK
    }

    #[win32_derive::dllexport]
    pub fn ConnectEx(
        _ctx: &mut Context,
        _this: u32,
        _dwFlags: u32,
        _lpguidSP: u32,
        lplpDP3: u32,
        _pUnkOuter: u32,
    ) -> u32 {
        if lplpDP3 != 0
            && crate::Ptr::<u32>::new(lplpDP3)
                .write(&mut _ctx.memory, 0)
                .is_none()
        {
            return E_POINTER;
        }
        E_FAIL
    }

    #[win32_derive::dllexport]
    pub fn RegisterApplication(
        _ctx: &mut Context,
        _this: u32,
        _dwFlags: u32,
        _lpAppDesc: u32,
    ) -> u32 {
        E_FAIL
    }

    #[win32_derive::dllexport]
    pub fn UnregisterApplication(
        _ctx: &mut Context,
        _this: u32,
        _dwFlags: u32,
        _lpguidApplication: u32,
    ) -> u32 {
        E_FAIL
    }

    #[win32_derive::dllexport]
    pub fn WaitForConnectionSettings(_ctx: &mut Context, _this: u32, _dwFlags: u32) -> u32 {
        E_FAIL
    }
}

/// `IDirectPlay4A` object: a DirectPlay instance whose service providers
/// enumerate but cannot actually connect.
///
/// The game creates this through `CoCreateInstance(CLSID_DirectPlay)` inside
/// `NETMGR.Initialize()`; without it the manager stores a null interface
/// pointer and later virtual calls crash the guest. `EnumConnections` reports
/// the four providers a retail dplayx install registers under
/// `HKLM\Software\Microsoft\DirectPlay\Service Providers` so the
/// multiplayer connection list populates; session/provider-dependent methods
/// return the matching DPERR code since no transport is actually loaded.
pub mod directplay {
    use super::*;

    pub(super) const DP_OK: u32 = S_OK;
    const DPERR_NOCONNECTION: u32 = 0x8877_00AA;
    pub(super) const DPERR_INVALIDPARAMS: u32 = 0x8007_0057; // E_INVALIDARG
    pub(super) const DPERR_INVALIDFLAGS: u32 = 0x8877_0078; // MAKE_DPHRESULT(120)
    const DPERR_UNAVAILABLE: u32 = 0x8877_0154; // MAKE_DPHRESULT(340)
    const DPERR_OUTOFMEMORY: u32 = 0x8877_00C8; // MAKE_DPHRESULT(200)
    pub(super) const DPERR_BUFFERTOOSMALL: u32 = 0x8877_001e; // MAKE_DPHRESULT(30)

    /// `DPAID_TotalSize`: chunk carrying a DWORD with the whole blob size.
    pub(super) const DPAID_TOTALSIZE: GUID = GUID::new(
        0x1318_f560,
        0x912c,
        0x11d0,
        [0x9d, 0xaa, 0x00, 0xa0, 0xc9, 0x0a, 0x43, 0xcb],
    );
    /// `DPAID_ServiceProvider`: chunk carrying the service-provider GUID.
    pub(super) const DPAID_SERVICEPROVIDER: GUID = GUID::new(
        0x07d9_16c0,
        0xe0af,
        0x11cf,
        [0x9c, 0x4e, 0x00, 0xa0, 0xc9, 0x05, 0x42, 0x5e],
    );
    /// `DPAID_LobbyProvider`: chunk carrying a lobby-provider GUID.
    pub(super) const DPAID_LOBBYPROVIDER: GUID = GUID::new(
        0x59b9_5640,
        0x9667,
        0x11d0,
        [0xa7, 0x7d, 0x00, 0x00, 0xf8, 0x03, 0xab, 0xfc],
    );
    /// `DPAID_Phone`/`DPAID_Modem`/`DPAID_INet`: ANSI string chunks.
    pub(super) const DPAID_PHONE: GUID = GUID::new(
        0x78ec_89a0,
        0xe0af,
        0x11cf,
        [0x9c, 0x4e, 0x00, 0xa0, 0xc9, 0x05, 0x42, 0x5e],
    );
    pub(super) const DPAID_MODEM: GUID = GUID::new(
        0xf6dc_c200,
        0xa2fe,
        0x11d0,
        [0x9c, 0x4f, 0x00, 0xa0, 0xc9, 0x05, 0x42, 0x5e],
    );
    pub(super) const DPAID_INET: GUID = GUID::new(
        0xc4a5_4da0,
        0xe0af,
        0x11cf,
        [0x9c, 0x4e, 0x00, 0xa0, 0xc9, 0x05, 0x42, 0x5e],
    );
    /// `DPAID_PhoneW`/`DPAID_ModemW`/`DPAID_INetW`: the wide string chunks,
    /// invalid on the ANSI interface.
    pub(super) const DPAID_PHONEW: GUID = GUID::new(
        0xba5a_7a70,
        0x9dbf,
        0x11d0,
        [0x9c, 0xc1, 0x00, 0xa0, 0xc9, 0x05, 0x42, 0x5e],
    );
    pub(super) const DPAID_MODEMW: GUID = GUID::new(
        0x01fd_92e0,
        0xa2ff,
        0x11d0,
        [0x9c, 0x4f, 0x00, 0xa0, 0xc9, 0x05, 0x42, 0x5e],
    );
    pub(super) const DPAID_INETW: GUID = GUID::new(
        0xe632_32a0,
        0x9dbf,
        0x11d0,
        [0x9c, 0xc1, 0x00, 0xa0, 0xc9, 0x05, 0x42, 0x5e],
    );
    /// `DPAID_INetPort`: a 2-byte port chunk.
    pub(super) const DPAID_INETPORT: GUID = GUID::new(
        0xe452_4541,
        0x8ea5,
        0x11d1,
        [0x8a, 0x96, 0x00, 0x60, 0x97, 0xb0, 0x14, 0x11],
    );
    /// `DPAID_ComPort`: a 20-byte DPCOMPORTADDRESS chunk.
    pub(super) const DPAID_COMPORT: GUID = GUID::new(
        0xf2f0_ce00,
        0xe0af,
        0x11cf,
        [0x9c, 0x4e, 0x00, 0xa0, 0xc9, 0x05, 0x42, 0x5e],
    );

    /// `DPSPGUID_TCPIP`: "Internet TCP/IP Connection For DirectPlay".
    pub(super) const DPSPGUID_TCPIP: GUID = GUID::new(
        0x36e9_5ee0,
        0x8577,
        0x11cf,
        [0x96, 0x0c, 0x00, 0x80, 0xc7, 0x53, 0x4e, 0x82],
    );
    /// `DPSPGUID_IPX`: "IPX Connection For DirectPlay".
    pub(super) const DPSPGUID_IPX: GUID = GUID::new(
        0x685b_c400,
        0x9d2c,
        0x11cf,
        [0xa9, 0xcd, 0x00, 0xaa, 0x00, 0x68, 0x86, 0xe3],
    );
    /// `DPSPGUID_MODEM`: "Modem Connection For DirectPlay".
    pub(super) const DPSPGUID_MODEM: GUID = GUID::new(
        0x44ea_a760,
        0xcb68,
        0x11cf,
        [0x9c, 0x4e, 0x00, 0xa0, 0xc9, 0x05, 0x42, 0x5e],
    );
    /// `DPSPGUID_SERIAL`: "Serial Connection For DirectPlay".
    pub(super) const DPSPGUID_SERIAL: GUID = GUID::new(
        0x0f1d_6860,
        0x88d9,
        0x11cf,
        [0x9c, 0x4e, 0x00, 0xa0, 0xc9, 0x05, 0x42, 0x5e],
    );

    /// The stock `Service Providers` registry contents, in registry order.
    const SERVICE_PROVIDERS: [(GUID, &str); 4] = [
        (
            DPSPGUID_TCPIP,
            "Internet TCP/IP Connection For DirectPlay\0",
        ),
        (DPSPGUID_IPX, "IPX Connection For DirectPlay\0"),
        (DPSPGUID_MODEM, "Modem Connection For DirectPlay\0"),
        (DPSPGUID_SERIAL, "Serial Connection For DirectPlay\0"),
    ];

    /// A DirectPlay method that returns `ret` and stdcall-pops `nargs`
    /// parameters (including `this`).
    macro_rules! dp_stub {
        ($name:ident, $nargs:expr) => {
            dp_stub!($name, $nargs, DPERR_NOCONNECTION);
        };
        ($name:ident, $nargs:expr, $ret:expr) => {
            #[allow(non_snake_case)]
            pub fn $name(ctx: &mut Context) -> runtime::Cont {
                let esp = ctx.cpu.regs.esp;
                let return_addr = ctx.memory.read::<u32>(esp);
                log::debug!("dplayx {} (ret={return_addr:#x})", stringify!($name));
                ctx.cpu.regs.eax = $ret;
                ctx.cpu.regs.esp = esp.wrapping_add((1 + $nargs) * 4);
                ctx.indirect(return_addr)
            }
        };
    }

    /// Interfaces the object answers for. IDirectPlay2 through IDirectPlay4
    /// (A and W) share one vtable prefix, so the same vtable satisfies all
    /// of them; the legacy IDirectPlay v1 layout differs and is not offered.
    const IIDS: &[GUID] = &[
        IID_IDirectPlay2,
        IID_IDirectPlay2A,
        IID_IDirectPlay3,
        IID_IDirectPlay3A,
        IID_IDirectPlay4,
        IID_IDirectPlay4A,
    ];

    /// QueryInterface(this, riid, ppv).
    pub fn QueryInterface(ctx: &mut Context) -> runtime::Cont {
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
                Some(iid)
                    if iid == IID_IUnknown || iid == IID_NullUnknown || IIDS.contains(&iid) =>
                {
                    if ppv.write(&mut ctx.memory, this).is_none() {
                        ret = E_POINTER;
                    } else {
                        // QueryInterface AddRefs the returned interface pointer.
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
        ctx.cpu.regs.esp = esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    /// Initialize(this, lpGUID): a null GUID leaves the object unbound, which
    /// real DirectPlay allows; a specific provider cannot be loaded.
    pub fn Initialize(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let guid = ctx.memory.read::<u32>(esp.wrapping_add(8));
        log::debug!("dplayx Initialize guid={guid:#x} (ret={return_addr:#x})");
        ctx.cpu.regs.eax = if guid == 0 { DP_OK } else { DPERR_UNAVAILABLE };
        ctx.cpu.regs.esp = esp.wrapping_add(3 * 4);
        ctx.indirect(return_addr)
    }

    /// AddRef(this).
    pub fn AddRef(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        ctx.cpu.regs.eax = add_ref_object(this);
        ctx.cpu.regs.esp = esp.wrapping_add(2 * 4);
        ctx.indirect(return_addr)
    }

    /// Release(this): frees the interface block on the last reference.
    pub fn Release(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let this = ctx.memory.read::<u32>(esp.wrapping_add(4));
        let remaining = release_object(this);
        if remaining == 0 {
            kernel32::lock().process_heap.free(&mut ctx.memory, this);
        }
        ctx.cpu.regs.eax = remaining;
        ctx.cpu.regs.esp = esp.wrapping_add(2 * 4);
        ctx.indirect(return_addr)
    }

    dp_stub!(Close, 1, DP_OK);
    dp_stub!(EnumSessions, 6, DP_OK);

    /// EnumConnections(this, lpguidApplication, lpEnumCallback, lpContext,
    /// dwFlags): invokes the callback once per registered service provider
    /// when DPCONNECTION_DIRECTPLAY is set (the backwards-compatible default
    /// for dwFlags=0). `lpguidSP` is the provider GUID, `lpConnection` the
    /// provider's compound address blob — the {TotalSize, ServiceProvider}
    /// chunk pair DPL_CreateCompoundAddress writes — `dwConnectionSize` its
    /// size, `lpName` a DPNAME carrying the provider description, `dwFlags`
    /// this call's (normalized) flags, and `lpContext` the caller's context.
    /// The buffers only have to outlive each callback and are freed once it
    /// returns; a FALSE result stops the walk. DPCONNECTION_DIRECTPLAYLOBBY
    /// enumerates nothing: no lobby providers are installed.
    pub fn EnumConnections(ctx: &mut Context) -> runtime::Cont {
        const DPCONNECTION_DIRECTPLAY: u32 = 0x1;
        const DPCONNECTION_DIRECTPLAYLOBBY: u32 = 0x2;

        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let callback = ctx.memory.read::<u32>(esp.wrapping_add(12));
        let lp_context = ctx.memory.read::<u32>(esp.wrapping_add(16));
        let mut flags = ctx.memory.read::<u32>(esp.wrapping_add(20));
        log::debug!(
            "dplayx EnumConnections cb={callback:#x} ctx={lp_context:#x} \
             flags={flags:#x} (ret={return_addr:#x})"
        );
        if flags == 0 {
            flags = DPCONNECTION_DIRECTPLAY;
        }
        // A null-page callback would dispatch to a missing block and halt.
        let mut ret = if flags & (DPCONNECTION_DIRECTPLAY | DPCONNECTION_DIRECTPLAYLOBBY) == 0 {
            DPERR_INVALIDFLAGS
        } else if callback < 0x1000 {
            DPERR_INVALIDPARAMS
        } else {
            DP_OK
        };
        if ret == DP_OK && flags & DPCONNECTION_DIRECTPLAY != 0 {
            ret = enum_service_providers(ctx, callback, flags, lp_context);
        }
        ctx.cpu.regs.eax = ret;
        ctx.cpu.regs.esp = esp.wrapping_add(6 * 4);
        ctx.indirect(return_addr)
    }

    /// Invoke `callback` once per stock service provider until it returns
    /// FALSE. The API promises only that the buffers live for the callback's
    /// duration — the game copies everything it keeps (guid -> 0x6B2380,
    /// short name -> 0x6B2DE8, the blob into a fresh heap block) — so one
    /// scratch allocation serves all four arguments and is freed on return.
    /// Returns DP_OK or DPERR_OUTOFMEMORY.
    fn enum_service_providers(
        ctx: &mut Context,
        callback: u32,
        flags: u32,
        lp_context: u32,
    ) -> u32 {
        const ADDRESS_SIZE: u32 = 60;
        let callback = ctx.indirect(callback);
        for (guid, name) in SERVICE_PROVIDERS {
            let Some(base) = kernel32::lock()
                .process_heap
                .try_alloc(&mut ctx.memory, 16 + ADDRESS_SIZE + 16 + name.len() as u32)
            else {
                return DPERR_OUTOFMEMORY;
            };
            let (guid_addr, address, dpname) = (base, base + 16, base + 16 + ADDRESS_SIZE);
            let name_addr = dpname + 16;
            ctx.memory.write(guid_addr, guid);
            ctx.memory.write::<GUID>(address, DPAID_TOTALSIZE);
            ctx.memory.write::<u32>(address + 16, 4);
            ctx.memory.write::<u32>(address + 20, ADDRESS_SIZE);
            ctx.memory
                .write::<GUID>(address + 24, DPAID_SERVICEPROVIDER);
            ctx.memory.write::<u32>(address + 40, 16);
            ctx.memory.write::<GUID>(address + 44, guid);
            // DPNAME { dwSize, dwFlags=0, lpszShortNameA, lpszLongNameA=0 }
            ctx.memory.write::<u32>(dpname, 16);
            ctx.memory.write::<u32>(dpname + 4, 0);
            ctx.memory.write::<u32>(dpname + 8, name_addr);
            ctx.memory.write::<u32>(dpname + 12, 0);
            if let Some(dst) = ctx
                .memory
                .bytes
                .get_mut(name_addr as usize..name_addr as usize + name.len())
            {
                dst.copy_from_slice(name.as_bytes());
            }
            ctx.call32_x86(
                callback,
                vec![guid_addr, address, ADDRESS_SIZE, dpname, flags, lp_context],
            );
            let keep_going = ctx.cpu.regs.eax != 0;
            kernel32::lock().process_heap.free(&mut ctx.memory, base);
            if !keep_going {
                break;
            }
        }
        DP_OK
    }
    /// InitializeConnection(this, lpConnection, dwFlags): binds the service
    /// provider named by the compound address's DPAID_ServiceProvider chunk.
    /// Loading the provider dll is a local operation, so a well-formed
    /// address naming one of the stock providers succeeds like it does on
    /// retail; an unknown or missing provider chunk cannot be loaded.
    pub fn InitializeConnection(ctx: &mut Context) -> runtime::Cont {
        let esp = ctx.cpu.regs.esp;
        let return_addr = ctx.memory.read::<u32>(esp);
        let address = ctx.memory.read::<u32>(esp.wrapping_add(8));
        log::debug!("dplayx InitializeConnection addr={address:#x} (ret={return_addr:#x})");
        ctx.cpu.regs.eax = match find_service_provider(ctx, address) {
            Some(guid) if SERVICE_PROVIDERS.iter().any(|(g, _)| *g == guid) => DP_OK,
            Some(_) => DPERR_UNAVAILABLE,
            None => DPERR_INVALIDPARAMS,
        };
        ctx.cpu.regs.esp = esp.wrapping_add(4 * 4);
        ctx.indirect(return_addr)
    }

    /// Walk a serialized compound address (a sequence of `DPADDRESS`
    /// {guidDataType, dwDataSize} chunks each followed by dwDataSize bytes,
    /// starting with a DPAID_TotalSize chunk holding the blob size) and
    /// return the GUID in its DPAID_ServiceProvider chunk.
    pub(super) fn find_service_provider(ctx: &mut Context, address: u32) -> Option<GUID> {
        if !crate::ddraw::guest_range(ctx, address, 24) {
            return None;
        }
        if ctx.memory.read::<GUID>(address) != DPAID_TOTALSIZE {
            return None;
        }
        if ctx.memory.read::<u32>(address + 16) != 4 {
            return None;
        }
        let total = ctx.memory.read::<u32>(address + 20);
        if total < 24 || !crate::ddraw::guest_range(ctx, address, total) {
            return None;
        }
        let mut offset = 24;
        while offset + 20 <= total {
            let chunk = address + offset;
            let size = ctx.memory.read::<u32>(chunk + 16);
            if size > total - offset - 20 {
                return None;
            }
            if ctx.memory.read::<GUID>(chunk) == DPAID_SERVICEPROVIDER {
                return (size == 16).then(|| ctx.memory.read::<GUID>(chunk + 20));
            }
            offset += 20 + size;
        }
        None
    }

    dp_stub!(AddPlayerToGroup, 3);
    dp_stub!(CreateGroup, 6);
    dp_stub!(CreatePlayer, 7);
    dp_stub!(DeletePlayerFromGroup, 3);
    dp_stub!(DestroyGroup, 2);
    dp_stub!(DestroyPlayer, 2);
    dp_stub!(EnumGroupPlayers, 6);
    dp_stub!(EnumGroups, 5);
    dp_stub!(EnumPlayers, 5);
    dp_stub!(GetCaps, 3);
    dp_stub!(GetGroupData, 5);
    dp_stub!(GetGroupName, 4);
    dp_stub!(GetMessageCount, 3);
    dp_stub!(GetPlayerAddress, 4);
    dp_stub!(GetPlayerCaps, 4);
    dp_stub!(GetPlayerData, 5);
    dp_stub!(GetPlayerName, 4);
    dp_stub!(GetSessionDesc, 3);
    dp_stub!(Open, 3);
    dp_stub!(Receive, 6);
    dp_stub!(Send, 6);
    dp_stub!(SetGroupData, 5);
    dp_stub!(SetGroupName, 4);
    dp_stub!(SetPlayerData, 5);
    dp_stub!(SetPlayerName, 4);
    dp_stub!(SetSessionDesc, 3);
    dp_stub!(AddGroupToGroup, 3);
    dp_stub!(CreateGroupInGroup, 7);
    dp_stub!(DeleteGroupFromGroup, 3);
    dp_stub!(EnumGroupsInGroup, 6);
    dp_stub!(GetGroupConnectionSettings, 5);
    dp_stub!(SecureOpen, 5);
    dp_stub!(SendChatMessage, 5);
    dp_stub!(SetGroupConnectionSettings, 4);
    dp_stub!(StartSession, 3);
    dp_stub!(GetGroupFlags, 3);
    dp_stub!(GetGroupParent, 3);
    dp_stub!(GetPlayerAccount, 5);
    dp_stub!(GetPlayerFlags, 3);
    dp_stub!(GetGroupOwner, 3);
    dp_stub!(SetGroupOwner, 3);
    dp_stub!(SendEx, 10);
    dp_stub!(GetMessageQueue, 6);
    dp_stub!(CancelMessage, 3);
    dp_stub!(CancelPriority, 4);

    pub const VTABLE_FUNCS: [ContFn; 53] = [
        QueryInterface,
        AddRef,
        Release,
        // IDirectPlay2
        AddPlayerToGroup,
        Close,
        CreateGroup,
        CreatePlayer,
        DeletePlayerFromGroup,
        DestroyGroup,
        DestroyPlayer,
        EnumGroupPlayers,
        EnumGroups,
        EnumPlayers,
        EnumSessions,
        GetCaps,
        GetGroupData,
        GetGroupName,
        GetMessageCount,
        GetPlayerAddress,
        GetPlayerCaps,
        GetPlayerData,
        GetPlayerName,
        GetSessionDesc,
        Initialize,
        Open,
        Receive,
        Send,
        SetGroupData,
        SetGroupName,
        SetPlayerData,
        SetPlayerName,
        SetSessionDesc,
        // IDirectPlay3
        AddGroupToGroup,
        CreateGroupInGroup,
        DeleteGroupFromGroup,
        EnumConnections,
        EnumGroupsInGroup,
        GetGroupConnectionSettings,
        InitializeConnection,
        SecureOpen,
        SendChatMessage,
        SetGroupConnectionSettings,
        StartSession,
        GetGroupFlags,
        GetGroupParent,
        GetPlayerAccount,
        GetPlayerFlags,
        // IDirectPlay4
        GetGroupOwner,
        SetGroupOwner,
        SendEx,
        GetMessageQueue,
        CancelMessage,
        CancelPriority,
    ];

    static mut VTABLE: u32 = 0;

    fn vtable(ctx: &mut Context) -> u32 {
        unsafe {
            if VTABLE == 0 {
                let mut kernel32 = kernel32::lock();
                if let Some((addr, blocks)) =
                    init_vtable(ctx, &mut kernel32.process_heap, 0xfafd_2000, &VTABLE_FUNCS)
                {
                    VTABLE = addr;
                    drop(kernel32);
                    add_blocks(ctx, blocks);
                    log::debug!("IDirectPlay4A vtable allocated at {addr:#x}");
                }
            }
            VTABLE
        }
    }

    /// `CoCreateInstance` body for `CLSID_DirectPlay`.
    pub fn create(ctx: &mut Context, riid: u32, ppv: u32) -> u32 {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return E_POINTER;
        }
        let ppv_ptr = crate::Ptr::<u32>::new(ppv);
        let iid = match read_guid(ctx, riid) {
            Some(iid) => iid,
            None => {
                if ppv_ptr.write(&mut ctx.memory, 0).is_none() {
                    return E_POINTER;
                }
                return E_NOINTERFACE;
            }
        };
        if !(iid == IID_IUnknown || iid == IID_NullUnknown || IIDS.contains(&iid)) {
            if ppv_ptr.write(&mut ctx.memory, 0).is_none() {
                return E_POINTER;
            }
            return E_NOINTERFACE;
        }
        let vtable = vtable(ctx);
        if vtable == 0 {
            if ppv_ptr.write(&mut ctx.memory, 0).is_none() {
                return E_POINTER;
            }
            return E_OUTOFMEMORY;
        }
        let kernel32 = kernel32::lock();
        let Some(obj) = kernel32.process_heap.try_alloc(&mut ctx.memory, 4) else {
            return E_OUTOFMEMORY;
        };
        drop(kernel32);
        ctx.memory.write(obj, vtable);
        if ppv_ptr.write(&mut ctx.memory, obj).is_none() {
            return E_POINTER;
        }
        register_object(obj);
        S_OK
    }
}

/// The original `dplayx.dll` exported `DirectPlayCreate`; MM2 does not import
/// it directly, but keep the existing no-op for completeness.
#[win32_derive::dllexport]
pub fn ordinal1(_ctx: &mut Context, _lpGuid: u32, _lplpDirectPlay: u32, _pUnkOuter: u32) -> u32 {
    E_NOTIMPL
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime::{BlockCache, CPU, Cont, Context, Memory};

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

    fn write_guid(ctx: &mut Context, addr: u32, guid: &GUID) {
        ctx.memory.write::<GUID>(addr, *guid);
    }

    #[test]
    fn query_interface_answers_for_iunknown_and_lobby3a() {
        let mut ctx = context();
        write_guid(&mut ctx, 0x1000, &IID_IUnknown);
        write_guid(&mut ctx, 0x1020, &IID_IDirectPlayLobby3A);

        assert_eq!(
            IDirectPlayLobby3A::QueryInterface(&mut ctx, 0x2000, 0x1000, 0x1100),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(0x1100), 0x2000);

        assert_eq!(
            IDirectPlayLobby3A::QueryInterface(&mut ctx, 0x2000, 0x1020, 0x1100),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(0x1100), 0x2000);

        assert_eq!(
            IDirectPlayLobby3A::QueryInterface(&mut ctx, 0x2000, 0x1000, 0),
            E_POINTER
        );
    }

    #[test]
    fn query_interface_rejects_unknown_iid() {
        let mut ctx = context();
        let unknown = GUID::new(0x1234_5678, 0x9abc, 0xdef0, [1, 2, 3, 4, 5, 6, 7, 8]);
        write_guid(&mut ctx, 0x1000, &unknown);

        assert_eq!(
            IDirectPlayLobby3A::QueryInterface(&mut ctx, 0x2000, 0x1000, 0x1100),
            E_NOINTERFACE
        );
        assert_eq!(ctx.memory.read::<u32>(0x1100), 0);
    }

    #[test]
    fn connect_rejects_low_and_writes_valid_output_pointer() {
        let mut ctx = context();

        assert_eq!(
            IDirectPlayLobby3A::Connect(&mut ctx, 0, 0, 0x500, 0),
            E_POINTER
        );

        assert_eq!(
            IDirectPlayLobby3A::Connect(&mut ctx, 0, 0, 0x3000, 0),
            E_FAIL
        );
        assert_eq!(ctx.memory.read::<u32>(0x3000), 0);

        assert_eq!(IDirectPlayLobby3A::Connect(&mut ctx, 0, 0, 0, 0), E_FAIL);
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

    #[test]
    fn lobby_object_lifetime_addref_release() {
        // create() registers the object at refs=1, QueryInterface AddRefs
        // the returned pointer, and the last Release frees the heap block.
        let mut ctx = context();
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x1000);
        }

        const PPV: u32 = 0x3000;
        const RIID: u32 = 0x3800;
        write_guid(&mut ctx, RIID, &IID_IDirectPlayLobby3A);
        assert_eq!(IDirectPlayLobby3A::create(&mut ctx, RIID, PPV), S_OK);
        let obj = ctx.memory.read::<u32>(PPV);
        assert_ne!(obj, 0);
        assert_eq!(objects().get(&obj), Some(&1));

        write_guid(&mut ctx, RIID, &IID_IUnknown);
        assert_eq!(
            IDirectPlayLobby3A::QueryInterface(&mut ctx, obj, RIID, PPV + 4),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(PPV + 4), obj);
        assert_eq!(objects().get(&obj), Some(&2));

        assert_eq!(IDirectPlayLobby3A::AddRef(&mut ctx, obj), 3);
        assert_eq!(IDirectPlayLobby3A::Release(&mut ctx, obj), 2);
        assert_eq!(IDirectPlayLobby3A::Release(&mut ctx, obj), 1);
        assert_eq!(IDirectPlayLobby3A::Release(&mut ctx, obj), 0);
        assert!(!objects().contains_key(&obj));
    }

    #[test]
    fn directplay_object_lifetime_addref_release() {
        // The CoCreateInstance(CLSID_DirectPlay) object counts real
        // references through its raw vtable thunks and frees the interface
        // block on the last Release.
        let mut ctx = context();
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x1000);
        }

        const PPV: u32 = 0x3000;
        const RIID: u32 = 0x3800;
        write_guid(&mut ctx, RIID, &IID_IDirectPlay4A);
        assert_eq!(directplay::create(&mut ctx, RIID, PPV), S_OK);
        let obj = ctx.memory.read::<u32>(PPV);
        assert_ne!(obj, 0);
        assert_eq!(objects().get(&obj), Some(&1));

        write_guid(&mut ctx, RIID, &IID_IUnknown);
        call_raw(&mut ctx, directplay::QueryInterface, &[obj, RIID, PPV + 4]);
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        assert_eq!(ctx.memory.read::<u32>(PPV + 4), obj);
        assert_eq!(objects().get(&obj), Some(&2));

        call_raw(&mut ctx, directplay::AddRef, &[obj]);
        assert_eq!(ctx.cpu.regs.eax, 3);
        call_raw(&mut ctx, directplay::Release, &[obj]);
        assert_eq!(ctx.cpu.regs.eax, 2);
        call_raw(&mut ctx, directplay::Release, &[obj]);
        assert_eq!(ctx.cpu.regs.eax, 1);
        call_raw(&mut ctx, directplay::Release, &[obj]);
        assert_eq!(ctx.cpu.regs.eax, 0);
        assert!(!objects().contains_key(&obj));
    }

    /// Guest callback standing in for the game's `LPDPENUMCONNECTIONSCALLBACK`:
    /// records each provider's GUID data1, blob size, flags, context, the SP
    /// GUID parsed back out of the blob, and the DPNAME's short-name string.
    fn record_connection(ctx: &mut Context) -> Cont {
        let esp = ctx.cpu.regs.esp;
        let n = ctx.memory.read::<u32>(0x3000);
        let guid = ctx.memory.read::<u32>(esp + 4);
        let conn = ctx.memory.read::<u32>(esp + 8);
        ctx.memory
            .write::<u32>(0x3004 + n * 4, ctx.memory.read::<u32>(guid));
        ctx.memory
            .write::<u32>(0x3100 + n * 4, ctx.memory.read::<u32>(esp + 12));
        ctx.memory
            .write::<u32>(0x3200 + n * 4, ctx.memory.read::<u32>(esp + 20));
        ctx.memory
            .write::<u32>(0x3300 + n * 4, ctx.memory.read::<u32>(esp + 24));
        let sp = directplay::find_service_provider(ctx, conn)
            .map(|g| g.data1)
            .unwrap_or(0);
        ctx.memory.write::<u32>(0x3400 + n * 4, sp);
        let name = ctx.memory.read::<u32>(esp + 16);
        let short = ctx.memory.read::<u32>(name + 8);
        ctx.memory
            .write::<u32>(0x3500 + n * 4, ctx.memory.read::<u32>(short));
        ctx.memory.write::<u32>(0x3000, n + 1);
        // stop after the second provider to exercise the FALSE break
        ctx.cpu.regs.eax = (n + 1 != 2) as u32;
        ctx.ret32(24)
    }

    #[test]
    fn enum_connections_reports_stock_providers() {
        let mut ctx = context();
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x1000);
        }
        ctx.blocks = Box::leak(vec![(0x2000u32, record_connection as ContFn)].into_boxed_slice());

        // EnumConnections(this, app, cb, ctx, flags=1): two of the four stock
        // providers arrive before the callback's FALSE stops the walk.
        call_raw(
            &mut ctx,
            directplay::EnumConnections,
            &[0x100, 0, 0x2000, 0xbeef, 1],
        );
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        assert_eq!(ctx.memory.read::<u32>(0x3000), 2);
        assert_eq!(ctx.memory.read::<u32>(0x3004), 0x36e9_5ee0); // TCPIP
        assert_eq!(ctx.memory.read::<u32>(0x3008), 0x685b_c400); // IPX
        for i in 0..2u32 {
            // 60-byte compound address whose SP chunk holds the same GUID.
            assert_eq!(ctx.memory.read::<u32>(0x3100 + i * 4), 60);
            assert_eq!(ctx.memory.read::<u32>(0x3200 + i * 4), 1);
            assert_eq!(ctx.memory.read::<u32>(0x3300 + i * 4), 0xbeef);
            assert_eq!(
                ctx.memory.read::<u32>(0x3400 + i * 4),
                ctx.memory.read::<u32>(0x3004 + i * 4)
            );
            // First four bytes of the DPNAME short-name string ("Inte"/"IPX ").
            assert_ne!(ctx.memory.read::<u32>(0x3500 + i * 4), 0);
        }
        assert_eq!(&ctx.memory.bytes[0x3500..0x3504], b"Inte");
        assert_eq!(&ctx.memory.bytes[0x3504..0x3508], b"IPX ");

        // flags=0 means the same thing as DPCONNECTION_DIRECTPLAY.
        ctx.memory.write::<u32>(0x3000, 0);
        call_raw(
            &mut ctx,
            directplay::EnumConnections,
            &[0x100, 0, 0x2000, 0xbeef, 0],
        );
        assert_eq!(ctx.cpu.regs.eax, S_OK);
        assert_eq!(ctx.memory.read::<u32>(0x3000), 2);
    }

    #[test]
    fn enum_connections_validates_flags_and_callback() {
        let mut ctx = context();
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x1000);
        }

        call_raw(&mut ctx, directplay::EnumConnections, &[0x100, 0, 0, 0, 1]);
        assert_eq!(ctx.cpu.regs.eax, 0x8007_0057); // E_INVALIDARG
        call_raw(
            &mut ctx,
            directplay::EnumConnections,
            &[0x100, 0, 0x2000, 0, 4],
        );
        assert_eq!(ctx.cpu.regs.eax, 0x8877_0078); // DPERR_INVALIDFLAGS
    }

    #[test]
    fn initialize_connection_accepts_a_stock_provider_address() {
        let mut ctx = context();
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x1000);
        }
        // {TotalSize:4=60, ServiceProvider:16=TCP/IP} at 0x2000.
        write_guid(&mut ctx, 0x2000, &directplay::DPAID_TOTALSIZE);
        ctx.memory.write::<u32>(0x2010, 4);
        ctx.memory.write::<u32>(0x2014, 60);
        write_guid(&mut ctx, 0x2018, &directplay::DPAID_SERVICEPROVIDER);
        ctx.memory.write::<u32>(0x2028, 16);
        write_guid(&mut ctx, 0x202c, &directplay::DPSPGUID_TCPIP);
        call_raw(
            &mut ctx,
            directplay::InitializeConnection,
            &[0x100, 0x2000, 0],
        );
        assert_eq!(ctx.cpu.regs.eax, S_OK);

        // An unknown provider cannot be loaded; a malformed blob is invalid.
        write_guid(&mut ctx, 0x202c, &IID_IUnknown);
        call_raw(
            &mut ctx,
            directplay::InitializeConnection,
            &[0x100, 0x2000, 0],
        );
        assert_eq!(ctx.cpu.regs.eax, 0x8877_0154); // DPERR_UNAVAILABLE
        call_raw(
            &mut ctx,
            directplay::InitializeConnection,
            &[0x100, 0x2004, 0],
        );
        assert_eq!(ctx.cpu.regs.eax, 0x8007_0057); // E_INVALIDARG
    }

    #[test]
    fn create_compound_address_serializes_elements() {
        let mut ctx = context();
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x1000);
        }
        use directplay::*;
        // Two elements at 0x2000: {ServiceProvider, 16, &0x2400(TCPIP)},
        // {INet, 12, &0x2500("127.0.0.1\0")}.
        write_guid(&mut ctx, 0x2000, &DPAID_SERVICEPROVIDER);
        ctx.memory.write::<u32>(0x2010, 16);
        ctx.memory.write::<u32>(0x2014, 0x2400);
        write_guid(&mut ctx, 0x2018, &DPAID_INET);
        ctx.memory.write::<u32>(0x2028, 12);
        ctx.memory.write::<u32>(0x202c, 0x2500);
        write_guid(&mut ctx, 0x2400, &DPSPGUID_TCPIP);
        ctx.memory.bytes[0x2500..0x250c].copy_from_slice(b"127.0.0.1\0\0\0");

        // Size query: null buffer reports the required size.
        ctx.memory.write::<u32>(0x3000, 0);
        assert_eq!(
            IDirectPlayLobby3A::CreateCompoundAddress(&mut ctx, 0x100, 0x2000, 2, 0, 0x3000),
            0x8877_001e // DPERR_BUFFERTOOSMALL
        );
        assert_eq!(ctx.memory.read::<u32>(0x3000), 24 + 36 + 32);
        // Undersized buffer reports the same.
        ctx.memory.write::<u32>(0x3000, 10);
        assert_eq!(
            IDirectPlayLobby3A::CreateCompoundAddress(&mut ctx, 0x100, 0x2000, 2, 0x2800, 0x3000),
            0x8877_001e
        );
        // Full buffer serializes: {TotalSize:4=92, ServiceProvider:16=TCPIP,
        // INet:12="127.0.0.1\0"}.
        assert_eq!(
            IDirectPlayLobby3A::CreateCompoundAddress(&mut ctx, 0x100, 0x2000, 2, 0x2800, 0x3000),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(0x2800 + 20), 92); // TotalSize data
        assert_eq!(
            directplay::find_service_provider(&mut ctx, 0x2800),
            Some(DPSPGUID_TCPIP)
        );
        // INet chunk at 0x283C: {guid, dwDataSize=12} then the string.
        assert_eq!(ctx.memory.read::<u32>(0x283c + 16), 12);
        assert_eq!(&ctx.memory.bytes[0x2850..0x285c], b"127.0.0.1\0\0\0");
    }
}
