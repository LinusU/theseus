use super::GUID;

pub(super) const IID_IDIRECTDRAW2: GUID = GUID::new(
    0xb3a6f3e0,
    0x2b43,
    0x11cf,
    [0xa2, 0xde, 0x00, 0xaa, 0x00, 0xb9, 0x33, 0x56],
);

pub mod IDirectDraw2 {
    use runtime::Context;

    use super::super::{DD, IDirectDraw, IDirectDraw7};
    use crate::{Ptr, heap::Heap};

    // The first 23 slots use the original DirectDraw ABI except for
    // SetDisplayMode, which adds refresh rate and flags in version 2.
    pub use IDirectDraw::{
        AddRef_stdcall, Compact_stdcall, CreateClipper_stdcall, CreatePalette_stdcall,
        CreateSurface_stdcall, DuplicateSurface_stdcall, EnumDisplayModes_stdcall,
        EnumSurfaces_stdcall, FlipToGDISurface_stdcall, GetCaps_stdcall, GetDisplayMode_stdcall,
        GetFourCCCodes_stdcall, GetGDISurface_stdcall, GetMonitorFrequency_stdcall,
        GetScanLine_stdcall, GetVerticalBlankStatus_stdcall, Initialize_stdcall,
        QueryInterface_stdcall, Release_stdcall, RestoreDisplayMode_stdcall,
        SetCooperativeLevel_stdcall, WaitForVerticalBlank_stdcall,
    };
    pub use IDirectDraw7::SetDisplayMode_stdcall;

    pub const VTABLE_ENTRIES: [&str; 24] = [
        "QueryInterface",
        "AddRef",
        "Release",
        "Compact",
        "CreateClipper",
        "CreatePalette",
        "CreateSurface",
        "DuplicateSurface",
        "EnumDisplayModes",
        "EnumSurfaces",
        "FlipToGDISurface",
        "GetCaps",
        "GetDisplayMode",
        "GetFourCCCodes",
        "GetGDISurface",
        "GetMonitorFrequency",
        "GetScanLine",
        "GetVerticalBlankStatus",
        "Initialize",
        "RestoreDisplayMode",
        "SetCooperativeLevel",
        "SetDisplayMode",
        "WaitForVerticalBlank",
        "GetAvailableVidMem",
    ];

    #[win32_derive::dllexport]
    pub fn GetAvailableVidMem(
        ctx: &mut Context,
        this: u32,
        caps: Ptr<u32>,
        total: Ptr<u32>,
        free: Ptr<u32>,
    ) -> DD {
        IDirectDraw7::GetAvailableVidMem(ctx, this, Ptr::new(caps.addr), total, free)
    }

    pub static mut VTABLE: u32 = 0;

    pub(in crate::ddraw) fn new(ctx: &mut Context, heap: &mut Heap) -> u32 {
        let address = heap.alloc(&mut ctx.memory, 4);
        ctx.memory.write(address, unsafe { VTABLE });
        address
    }
}
