use runtime::Context;

use zerocopy::FromBytes;

use crate::{ddraw::GUID, dinput, dsound};

pub(crate) const IID_IUNKNOWN: GUID = GUID::new(0, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);

pub(crate) fn read_guid(ctx: &Context, address: u32) -> Option<GUID> {
    let start = address as usize;
    if start < 0x1000 {
        return None;
    }
    let bytes = ctx.memory.bytes.get(start..start.checked_add(16)?)?;
    GUID::read_from_bytes(bytes).ok()
}

#[win32_derive::dllexport]
pub fn CoInitialize(_ctx: &mut Context, _pvReserved: u32) -> u32 /* HRESULT */ {
    0 // S_OK
}

#[win32_derive::dllexport]
pub fn CoUninitialize(_ctx: &mut Context) {}

// Translated COM implementations stay loaded for the life of the process.
#[win32_derive::dllexport]
pub fn CoFreeUnusedLibraries(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn CoFileTimeToDosDateTime(
    ctx: &mut Context,
    file: crate::Ptr<u64>,
    date: crate::Ptr<u16>,
    time: crate::Ptr<u16>,
) -> bool {
    crate::kernel32::FileTimeToDosDateTime(ctx, file, date, time)
}

#[win32_derive::dllexport]
pub fn CoCreateInstance(
    ctx: &mut Context,
    class: u32,
    outer: u32,
    context: u32,
    interface: u32,
    out: u32,
) -> u32 /* HRESULT */ {
    const E_POINTER: u32 = 0x8000_4003;
    const E_NOINTERFACE: u32 = 0x8000_4002;
    const CLASS_E_NOAGGREGATION: u32 = 0x8004_0110;
    const REGDB_E_CLASSNOTREG: u32 = 0x8004_0154;
    const CLSCTX_INPROC_SERVER: u32 = 1;
    if out < 0x1000 {
        return E_POINTER;
    }
    let Some(slot) = ctx
        .memory
        .bytes
        .get_mut(out as usize..)
        .and_then(|bytes| bytes.get_mut(..4))
    else {
        return E_POINTER;
    };
    slot.fill(0);
    let Some(class) = read_guid(ctx, class) else {
        return E_POINTER;
    };
    let Some(interface) = read_guid(ctx, interface) else {
        return E_POINTER;
    };
    if (class != dsound::CLSID_DIRECTSOUND && class != dinput::CLSID_DIRECTINPUT)
        || context & CLSCTX_INPROC_SERVER == 0
    {
        return REGDB_E_CLASSNOTREG;
    }
    if outer != 0 {
        return CLASS_E_NOAGGREGATION;
    }
    if class == dinput::CLSID_DIRECTINPUT {
        return dinput::create_com(ctx, interface, out);
    }
    if interface != dsound::IID_IDIRECTSOUND && interface != IID_IUNKNOWN {
        return E_NOINTERFACE;
    }
    dsound::DirectSoundCreate(ctx, 0, out, 0)
}
