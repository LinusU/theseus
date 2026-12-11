use runtime::*;
use zerocopy::FromBytes;

use crate::{
    Ptr, RECT,
    ddraw::{GUID, state, types::*},
    gdi32,
    gdi32::HDC,
    heap::Heap,
    kernel32, stub,
    user32::HWND,
};

pub const IID_IDirectDraw7: GUID = GUID::new(
    0x15e65ec0,
    0x3b9c,
    0x11d2,
    [0xb9, 0x2f, 0x00, 0x60, 0x97, 0x97, 0xea, 0x5b],
);

#[repr(C)]
#[derive(zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct DDDEVICEIDENTIFIER2 {
    driver: [u8; 512],
    description: [u8; 512],
    driver_version: [u32; 2],
    vendor_id: u32,
    device_id: u32,
    subsystem_id: u32,
    revision: u32,
    identifier: GUID,
    whql_level: u32,
}

pub mod IDirectDraw7 {
    use super::*;

    pub const VTABLE_ENTRIES: [&str; 30] = [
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
        "GetSurfaceFromDC",
        "RestoreAllSurfaces",
        "TestCooperativeLevel",
        "GetDeviceIdentifier",
        "StartModeTest",
        "EvaluateMode",
    ];

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: Ptr<GUID>, ppv: Ptr<u32>) -> DD {
        super::super::ddraw::query_interface(ctx, this, riid, ppv)
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        super::super::ddraw::add_ref(this)
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        super::super::ddraw::release(ctx, this)
    }

    #[win32_derive::dllexport]
    pub fn Compact(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn CreateClipper(
        ctx: &mut Context,
        _this: u32,
        flags: u32,
        out: Ptr<u32>,
        outer: u32,
    ) -> DD {
        super::super::DirectDrawCreateClipper(ctx, flags, out, outer)
    }

    #[win32_derive::dllexport]
    pub fn CreatePalette(
        _ctx: &mut Context,
        _this: u32,
        _flags: u32,
        _lpColorTable: u32,
        _lplpPalette: u32,
        _pUnkOuter: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn CreateSurface(
        ctx: &mut Context,
        this: u32,
        lpDDSurfaceDesc2: u32,
        lplpDDSurface: u32,
        _pUnkOuter: u32,
    ) -> DD {
        let mut ddraw = state().get_ddraw(this);
        let desc = <DDSURFACEDESC2>::read_from_prefix(&ctx.memory[lpDDSurfaceDesc2..])
            .unwrap()
            .0;
        if desc.dwFlags.contains(DDSD::PIXELFORMAT)
            && desc.ddpfPixelFormat.dwFlags & super::super::dxt::FOURCC != 0
            && super::super::dxt::Dxt::from_format(&desc.ddpfPixelFormat).is_none()
        {
            ctx.memory.write(lplpDDSurface, 0u32);
            return DD::ERR_UNSUPPORTED;
        }

        let mut lock = kernel32::lock();
        let surface = ddraw.create_surface(&desc, &mut || {
            IDirectDrawSurface7::new(ctx, &mut lock.process_heap)
        });
        ctx.memory.write(lplpDDSurface, surface.borrow().addr);

        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn DuplicateSurface(
        _ctx: &mut Context,
        _this: u32,
        _lpDDSurface: u32,
        _lplpDupDDSurface: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn EnumDisplayModes(
        ctx: &mut Context,
        _this: u32,
        _flags: u32,
        filter: Ptr<DDSURFACEDESC2>,
        user_context: u32,
        callback: u32,
    ) -> DD {
        if callback == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let filter = filter.read(&ctx.memory);
        let callback = ctx.indirect32(callback);
        let size = std::mem::size_of::<DDSURFACEDESC2>() as u32;
        let buffer = kernel32::lock().process_heap.alloc(&mut ctx.memory, size);
        'enumerate: for (width, height) in crate::user32::DISPLAY_RESOLUTIONS {
            for bpp in [8, 16, 32] {
                if filter.as_ref().is_some_and(|filter| {
                    let flags = filter.dwFlags;
                    (flags.contains(DDSD::WIDTH) && filter.dwWidth != width)
                        || (flags.contains(DDSD::HEIGHT) && filter.dwHeight != height)
                        || (flags.contains(DDSD::PIXELFORMAT)
                            && filter.ddpfPixelFormat.dwRGBBitCount != bpp)
                }) {
                    continue;
                }
                ctx.memory
                    .write(buffer, display_mode(width, height, bpp / 8));
                ctx.call32_x86(callback, vec![buffer, user_context]);
                if ctx.cpu.regs.eax == 0 {
                    break 'enumerate;
                }
            }
        }
        kernel32::lock().process_heap.free(&mut ctx.memory, buffer);
        DD::OK
    }

    fn display_mode(width: u32, height: u32, bytes_per_pixel: u32) -> DDSURFACEDESC2 {
        DDSURFACEDESC2 {
            dwSize: std::mem::size_of::<DDSURFACEDESC2>() as u32,
            dwFlags: DDSD::WIDTH
                | DDSD::HEIGHT
                | DDSD::PITCH
                | DDSD::PIXELFORMAT
                | DDSD::REFRESHRATE,
            dwWidth: width,
            dwHeight: height,
            lPitch_dwLinearSize: width * bytes_per_pixel,
            dwMipMapCount_dwRefreshRate_dwSrcVBHandle: 60,
            ddpfPixelFormat: super::super::format_for_bpp(bytes_per_pixel),
            ..Default::default()
        }
    }

    #[win32_derive::dllexport]
    pub fn EnumSurfaces(
        _ctx: &mut Context,
        _this: u32,
        _flags: u32,
        _lpSurfaceDesc2: u32,
        _lpContext: u32,
        _lpEnumCallback: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn FlipToGDISurface(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, _this: u32, driver: Ptr<u32>, emulation: Ptr<u32>) -> DD {
        crate::ddraw::ddraw::write_driver_caps(ctx, driver, emulation)
    }

    #[win32_derive::dllexport]
    pub fn GetDisplayMode(ctx: &mut Context, this: u32, out: Ptr<DDSURFACEDESC2>) -> DD {
        let ddraw = state().get_ddraw(this);
        let (width, height) = ddraw.window.as_ref().map_or((640, 480), |window| {
            let window = window.borrow();
            (window.width, window.height)
        });
        if out
            .write(
                &mut ctx.memory,
                display_mode(width, height, ddraw.bytes_per_pixel),
            )
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetFourCCCodes(_ctx: &mut Context, _this: u32, _lpNumCodes: u32, _lpCodes: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetGDISurface(_ctx: &mut Context, _this: u32, _lplpGDISurface: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetMonitorFrequency(_ctx: &mut Context, _this: u32, _lpdwFrequency: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetScanLine(_ctx: &mut Context, _this: u32, _lpdwScanLine: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetVerticalBlankStatus(_ctx: &mut Context, _this: u32, _lpbIsInVB: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, _this: u32, _lpGUID: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn RestoreDisplayMode(ctx: &mut Context, this: u32) -> DD {
        super::super::IDirectDraw::RestoreDisplayMode(ctx, this)
    }

    #[win32_derive::dllexport]
    pub fn SetCooperativeLevel(_ctx: &mut Context, this: u32, hwnd: HWND, flags: u32) -> DD {
        state().get_ddraw(this).set_cooperative_level(hwnd, flags);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetDisplayMode(
        ctx: &mut Context,
        this: u32,
        width: u32,
        height: u32,
        bpp: u32,
        _refresh: u32,
        _flags: u32,
    ) -> DD {
        if width == 0 || height == 0 || !matches!(bpp, 8 | 16 | 24 | 32) {
            return DD::ERR_INVALIDPARAMS;
        }
        super::super::IDirectDraw::SetDisplayMode(ctx, this, width, height, bpp)
    }

    #[win32_derive::dllexport]
    pub fn WaitForVerticalBlank(_ctx: &mut Context, _this: u32, _flags: u32, _hEvent: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetAvailableVidMem(
        ctx: &mut Context,
        _this: u32,
        _caps: Ptr<DDSCAPS2>,
        total: Ptr<u32>,
        free: Ptr<u32>,
    ) -> DD {
        let (capacity, available) = crate::ddraw::ddraw::video_memory();
        if total.addr != 0 {
            total.write(&mut ctx.memory, capacity);
        }
        if free.addr != 0 {
            free.write(&mut ctx.memory, available);
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetSurfaceFromDC(_ctx: &mut Context, _this: u32, _hdc: HDC, _lplpDDSurface: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn RestoreAllSurfaces(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn TestCooperativeLevel(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetDeviceIdentifier(
        ctx: &mut Context,
        _this: u32,
        out: Ptr<DDDEVICEIDENTIFIER2>,
        flags: u32,
    ) -> DD {
        if flags & !1 != 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let mut driver = [0; 512];
        let mut description = [0; 512];
        driver[..super::super::DISPLAY_DRIVER.len()].copy_from_slice(super::super::DISPLAY_DRIVER);
        description[..super::super::DISPLAY_DESCRIPTION.len()]
            .copy_from_slice(super::super::DISPLAY_DESCRIPTION);
        let adapter = DDDEVICEIDENTIFIER2 {
            driver,
            description,
            driver_version: [0; 2],
            vendor_id: 0,
            device_id: 0,
            subsystem_id: 0,
            revision: 0,
            identifier: GUID::new(
                0x6301bfed,
                0x4ab4,
                0x44a5,
                [0x93, 0x6e, 0xc3, 0xa2, 0x77, 0x34, 0x23, 0x52],
            ),
            whql_level: 0,
        };
        if out.write(&mut ctx.memory, adapter).is_some() {
            DD::OK
        } else {
            DD::ERR_INVALIDPARAMS
        }
    }

    #[win32_derive::dllexport]
    pub fn StartModeTest(
        _ctx: &mut Context,
        _this: u32,
        _lpModesToTest: u32,
        _numEntries: u32,
        _flags: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn EvaluateMode(
        _ctx: &mut Context,
        _this: u32,
        _flags: u32,
        _pSecondsUntilTimeout: u32,
    ) -> DD {
        todo!()
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context, heap: &mut Heap) -> u32 {
        let addr = heap.alloc(&mut ctx.memory, 4);
        ctx.memory.write(addr, unsafe { VTABLE });
        addr
    }
}

pub mod IDirectDrawSurface7 {
    use super::*;

    pub const VTABLE_ENTRIES: [&str; 49] = [
        "QueryInterface",
        "AddRef",
        "Release",
        "AddAttachedSurface",
        "AddOverlayDirtyRect",
        "Blt",
        "BltBatch",
        "BltFast",
        "DeleteAttachedSurface",
        "EnumAttachedSurfaces",
        "EnumOverlayZOrders",
        "Flip",
        "GetAttachedSurface",
        "GetBltStatus",
        "GetCaps",
        "GetClipper",
        "GetColorKey",
        "GetDC",
        "GetFlipStatus",
        "GetOverlayPosition",
        "GetPalette",
        "GetPixelFormat",
        "GetSurfaceDesc",
        "Initialize",
        "IsLost",
        "Lock",
        "ReleaseDC",
        "Restore",
        "SetClipper",
        "SetColorKey",
        "SetOverlayPosition",
        "SetPalette",
        "Unlock",
        "UpdateOverlay",
        "UpdateOverlayDisplay",
        "UpdateOverlayZOrder",
        "GetDDInterface",
        "PageLock",
        "PageUnlock",
        "SetSurfaceDesc",
        "SetPrivateData",
        "GetPrivateData",
        "FreePrivateData",
        "GetUniquenessValue",
        "ChangeUniquenessValue",
        "SetPriority",
        "GetPriority",
        "SetLOD",
        "GetLOD",
    ];

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, iid: Ptr<GUID>, out: Ptr<u32>) -> DD {
        super::super::d3d_texture2::query_surface(ctx, this, iid, out)
    }

    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        super::super::IDirectDrawSurface::AddRef(ctx, this)
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        super::super::IDirectDrawSurface::Release(ctx, this)
    }

    #[win32_derive::dllexport]
    pub fn AddAttachedSurface(ctx: &mut Context, this: u32, lpDDSAttachedSurface: u32) -> DD {
        let surfaces = state().surf.borrow();
        let (Some(surface), Some(depth)) =
            (surfaces.get(&this), surfaces.get(&lpDDSAttachedSurface))
        else {
            return DD::ERR_INVALIDPARAMS;
        };
        if this == lpDDSAttachedSurface || !depth.borrow().caps.dwCaps.contains(DDSCAPS::ZBUFFER) {
            return DD::ERR_UNSUPPORTED;
        }
        let mut surface = surface.borrow_mut();
        if surface.z_buffer.is_some() {
            return DD::ERR_INVALIDPARAMS;
        }
        surface.z_buffer = Some(lpDDSAttachedSurface);
        drop(surface);
        drop(surfaces);
        AddRef(ctx, lpDDSAttachedSurface);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn AddOverlayDirtyRect(_ctx: &mut Context, _this: u32, _lpRect: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn Blt(
        ctx: &mut Context,
        this: u32,
        lpDestRect: u32,
        lpDDSrcSurface: u32,
        lpSrcRect: u32,
        dwFlags: u32,
        lpDDBltFx: u32,
    ) -> DD {
        crate::ddraw::ddraw::blt(
            ctx,
            this,
            lpDestRect,
            lpDDSrcSurface,
            lpSrcRect,
            dwFlags,
            lpDDBltFx,
        )
    }

    #[win32_derive::dllexport]
    pub fn BltBatch(
        _ctx: &mut Context,
        _this: u32,
        _lpDDBltBatch: u32,
        _dwCount: u32,
        _dwFlags: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn BltFast(
        ctx: &mut Context,
        this: u32,
        dwX: u32,
        dwY: u32,
        lpDDSrcSurface: u32,
        lpSrcRect: Ptr<RECT>,
        dwTrans: u32,
    ) -> DD {
        crate::ddraw::ddraw::blt_fast(ctx, this, dwX, dwY, lpDDSrcSurface, lpSrcRect.addr, dwTrans)
    }

    #[win32_derive::dllexport]
    pub fn DeleteAttachedSurface(
        ctx: &mut Context,
        this: u32,
        _dwFlags: u32,
        lpDDSAttachedSurface: u32,
    ) -> DD {
        let surfaces = state().surf.borrow();
        let Some(surface) = surfaces.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let mut surface = surface.borrow_mut();
        if surface.z_buffer != Some(lpDDSAttachedSurface) {
            return DD::ERR_INVALIDPARAMS;
        }
        surface.z_buffer = None;
        drop(surface);
        drop(surfaces);
        Release(ctx, lpDDSAttachedSurface);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn EnumAttachedSurfaces(
        _ctx: &mut Context,
        _this: u32,
        _lpContext: u32,
        _lpEnumSurfacesCallback: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn EnumOverlayZOrders(
        _ctx: &mut Context,
        _this: u32,
        _dwFlags: u32,
        _lpContext: u32,
        _lpfnCallback: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn Flip(
        ctx: &mut Context,
        this: u32,
        _lpDDSurfaceTargetOverride: u32,
        _dwFlags: u32,
    ) -> DD {
        {
            let surfaces = state().surf.borrow_mut();
            let mut surface = surfaces.get(&this).unwrap().borrow_mut();
            surface.flip(&mut ctx.memory);
        }
        // A frame flip is the one thing a game does every frame no matter what
        // it's doing, so it's where we keep the audio mixer fed.
        crate::dsound::pump(ctx);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetAttachedSurface(
        ctx: &mut Context,
        this: u32,
        lpDDSCaps: Ptr<DDSCAPS2>,
        out: Ptr<u32>,
    ) -> DD {
        let Some(caps) = lpDDSCaps.read(&ctx.memory) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let surfaces = state().surf.borrow();
        let Some(surface) = surfaces.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let surface = surface.borrow();
        let address = if caps.dwCaps.contains(DDSCAPS::ZBUFFER) {
            surface.z_buffer
        } else {
            surface.attached.as_ref().and_then(|back| {
                let back = back.borrow();
                back.caps.dwCaps.contains(caps.dwCaps).then_some(back.addr)
            })
        };
        drop(surface);
        drop(surfaces);
        let Some(address) = address else {
            return DD::ERR_NOTFOUND;
        };
        if out.write(&mut ctx.memory, address).is_none() {
            return DD::ERR_INVALIDPARAMS;
        }
        AddRef(ctx, address);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetBltStatus(_ctx: &mut Context, _this: u32, _dwFlags: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetCaps(_ctx: &mut Context, _this: u32, _lpDDSCaps: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetClipper(ctx: &mut Context, this: u32, out: Ptr<u32>) -> DD {
        super::super::clipper::get_surface_clipper(ctx, this, out)
    }

    #[win32_derive::dllexport]
    pub fn GetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::ddraw::get_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    #[win32_derive::dllexport]
    pub fn GetDC(ctx: &mut Context, this: u32, lphDC: u32) -> DD {
        let surfaces = state().surf.borrow_mut();
        let mut surface = surfaces.get(&this).unwrap().borrow_mut();
        let pixels = surface.lock(&mut ctx.memory);
        let dc = gdi32::lock().new_memory_dc(gdi32::Bitmap::new_simple(
            surface.width,
            surface.height,
            pixels,
        ));
        ctx.memory.write(lphDC, dc.to_raw());
        stub!(DD::OK)
    }

    #[win32_derive::dllexport]
    pub fn GetFlipStatus(_ctx: &mut Context, _this: u32, _dwFlags: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetOverlayPosition(_ctx: &mut Context, _this: u32, _lplX: u32, _lplY: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetPalette(_ctx: &mut Context, _this: u32, _lplpDDPalette: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetPixelFormat(ctx: &mut Context, this: u32, out: Ptr<DDPIXELFORMAT>) -> DD {
        let surfaces = state().surf.borrow();
        let Some(surface) = surfaces.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if out
            .write(&mut ctx.memory, surface.borrow().format.clone())
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetSurfaceDesc(ctx: &mut Context, this: u32, out: Ptr<DDSURFACEDESC2>) -> DD {
        let surfaces = state().surf.borrow();
        let Some(surface) = surfaces.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let surface = surface.borrow();
        if out.write(&mut ctx.memory, describe(&surface)).is_none() {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    fn describe(surface: &super::super::Surface) -> DDSURFACEDESC2 {
        let (layout, size) = surface.layout();
        DDSURFACEDESC2 {
            dwSize: std::mem::size_of::<DDSURFACEDESC2>() as u32,
            dwFlags: DDSD::WIDTH | DDSD::HEIGHT | layout | DDSD::PIXELFORMAT | DDSD::CAPS,
            dwWidth: surface.width,
            dwHeight: surface.height,
            lPitch_dwLinearSize: size,
            ddpfPixelFormat: surface.format.clone(),
            ddsCaps: surface.caps.clone(),
            ..Default::default()
        }
    }

    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, _this: u32, _lpDD: u32, _lpDDSurfaceDesc: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn IsLost(_ctx: &mut Context, this: u32) -> DD {
        // Surface storage remains resident across display mode and focus changes.
        if state().surf.borrow().contains_key(&this) {
            DD::OK
        } else {
            DD::ERR_INVALIDPARAMS
        }
    }

    #[win32_derive::dllexport]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        rect: Ptr<RECT>,
        out: Ptr<DDSURFACEDESC2>,
        _flags: u32,
        _event: u32,
    ) -> DD {
        let surfaces = state().surf.borrow();
        let Some(surface) = surfaces.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let mut surface = surface.borrow_mut();
        let mut desc = describe(&surface);
        let mut offset = 0;
        if rect.addr != 0
            && let Some(rect) = rect.read(&ctx.memory)
        {
            if rect.left < 0
                || rect.top < 0
                || rect.right <= rect.left
                || rect.bottom <= rect.top
                || rect.right as u32 > surface.width
                || rect.bottom as u32 > surface.height
            {
                return DD::ERR_INVALIDPARAMS;
            }
            if let Some(format) = super::super::dxt::Dxt::from_format(&surface.format) {
                if rect.left % 4 != 0 || rect.top % 4 != 0 {
                    return DD::ERR_INVALIDPARAMS;
                }
                offset = (rect.top as u32 / 4 * surface.width.div_ceil(4) + rect.left as u32 / 4)
                    * format.block_bytes();
                // A partial-width rectangle's rows are not contiguous.
                desc.dwFlags.remove(DDSD::LINEARSIZE);
                desc.dwFlags.insert(DDSD::PITCH);
                desc.lPitch_dwLinearSize = surface.width.div_ceil(4) * format.block_bytes();
            } else {
                offset = rect.top as u32 * desc.lPitch_dwLinearSize
                    + rect.left as u32 * surface.bytes_per_pixel;
            }
            desc.dwWidth = (rect.right - rect.left) as u32;
            desc.dwHeight = (rect.bottom - rect.top) as u32;
        }
        desc.dwFlags |= DDSD::LPSURFACE;
        desc.lpSurface = surface.lock(&mut ctx.memory) + offset;
        if out.write(&mut ctx.memory, desc).is_none() {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn ReleaseDC(ctx: &mut Context, this: u32, hDC: HDC) -> DD {
        let surfaces = state().surf.borrow_mut();
        let mut surface = surfaces.get(&this).unwrap().borrow_mut();
        gdi32::lock().release_dc(hDC);
        surface.unlock(&mut ctx.memory);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn Restore(_ctx: &mut Context, _this: u32) -> DD {
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetClipper(ctx: &mut Context, this: u32, clipper: u32) -> DD {
        super::super::clipper::set_surface_clipper(ctx, this, clipper)
    }

    #[win32_derive::dllexport]
    pub fn SetColorKey(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
        crate::ddraw::ddraw::set_color_key(ctx, this, dwFlags, lpDDColorKey)
    }

    #[win32_derive::dllexport]
    pub fn SetOverlayPosition(_ctx: &mut Context, _this: u32, _lX: i32, _lY: i32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn SetPalette(ctx: &mut Context, this: u32, lpDDPalette: u32) -> DD {
        super::super::IDirectDrawSurface::SetPalette(ctx, this, lpDDPalette)
    }

    #[win32_derive::dllexport]
    pub fn Unlock(ctx: &mut Context, this: u32, _lpRect: u32) -> DD {
        super::super::IDirectDrawSurface::Unlock(ctx, this, 0)
    }

    #[win32_derive::dllexport]
    pub fn UpdateOverlay(
        _ctx: &mut Context,
        _this: u32,
        _lpSrcRect: u32,
        _lpDDDestSurface: u32,
        _lpDestRect: u32,
        _dwFlags: u32,
        _lpDDOverlayFx: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn UpdateOverlayDisplay(_ctx: &mut Context, _this: u32, _dwFlags: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn UpdateOverlayZOrder(
        _ctx: &mut Context,
        _this: u32,
        _dwFlags: u32,
        _lpDDSurfaceReference: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetDDInterface(_ctx: &mut Context, _this: u32, _lplpDD: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn PageLock(_ctx: &mut Context, _this: u32, _dwFlags: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn PageUnlock(_ctx: &mut Context, _this: u32, _dwFlags: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn SetSurfaceDesc(
        _ctx: &mut Context,
        _this: u32,
        _lpDDSurfaceDesc2: u32,
        _dwFlags: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn SetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _guidTag: u32,
        _lpData: u32,
        _cbSize: u32,
        _dwFlags: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetPrivateData(
        _ctx: &mut Context,
        _this: u32,
        _guidTag: u32,
        _lpBuffer: u32,
        _lpcbBufferSize: u32,
    ) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn FreePrivateData(_ctx: &mut Context, _this: u32, _guidTag: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetUniquenessValue(_ctx: &mut Context, _this: u32, _lpValue: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn ChangeUniquenessValue(_ctx: &mut Context, _this: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn SetPriority(_ctx: &mut Context, _this: u32, _dwPriority: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetPriority(_ctx: &mut Context, _this: u32, _lpdwPriority: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn SetLOD(_ctx: &mut Context, _this: u32, _dwMaxLOD: u32) -> DD {
        todo!()
    }

    #[win32_derive::dllexport]
    pub fn GetLOD(_ctx: &mut Context, _this: u32, _lpdwMaxLOD: u32) -> DD {
        todo!()
    }

    pub static mut VTABLE: u32 = 0;
    pub fn new(ctx: &mut Context, heap: &mut Heap) -> u32 {
        let addr = heap.alloc(&mut ctx.memory, 4);
        ctx.memory.write(addr, unsafe { VTABLE });
        addr
    }
}
