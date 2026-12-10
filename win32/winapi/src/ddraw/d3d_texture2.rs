use runtime::Context;

use super::{DD, GUID, IDirectDrawSurface, IDirectDrawSurface7, state, types::DDSCAPS};
use crate::{Ptr, kernel32};

const IID_TEXTURE2: GUID = GUID::new(
    0x93281502,
    0x8cf8,
    0x11d0,
    [0x89, 0xab, 0, 0xa0, 0xc9, 0x05, 0x41, 0x29],
);
const IID_SURFACE7: GUID = GUID::new(
    0x06675a80,
    0x3b9b,
    0x11d2,
    [0xb9, 0x2f, 0, 0x60, 0x97, 0x97, 0xea, 0x5b],
);
const IID_SURFACE: GUID = GUID::new(
    0x6c14db81,
    0xa733,
    0x11ce,
    [0xa5, 0x21, 0, 0x20, 0xaf, 0x0b, 0xe5, 0x60],
);

pub(super) fn query_surface(ctx: &mut Context, this: u32, iid: Ptr<GUID>, out: Ptr<u32>) -> DD {
    let Some(iid) = iid.read(&ctx.memory) else {
        return DD::ERR_INVALIDPARAMS;
    };
    if out.write(&mut ctx.memory, 0).is_none() {
        return DD::ERR_INVALIDPARAMS;
    }
    let surfaces = state().surf.borrow();
    let Some(surface) = surfaces.get(&this) else {
        return DD::ERR_INVALIDPARAMS;
    };
    let mut surface = surface.borrow_mut();
    let interface = match iid {
        super::d3d7::IID_IUNKNOWN => this,
        IID_SURFACE if ctx.memory.read::<u32>(this) == unsafe { IDirectDrawSurface::VTABLE } => {
            this
        }
        IID_SURFACE7 if ctx.memory.read::<u32>(this) == unsafe { IDirectDrawSurface7::VTABLE } => {
            this
        }
        IID_TEXTURE2 if surface.caps.dwCaps.contains(DDSCAPS::TEXTURE) => {
            *surface.texture2.get_or_insert_with(|| {
                let address = kernel32::lock().process_heap.alloc(&mut ctx.memory, 4);
                ctx.memory
                    .write(address, unsafe { IDirect3DTexture2::VTABLE });
                state().legacy_textures.borrow_mut().insert(address, this);
                address
            })
        }
        _ => return DD::E_NOINTERFACE,
    };
    surface.refs += 1;
    out.write(&mut ctx.memory, interface);
    DD::OK
}

fn surface_of(texture: u32) -> Option<u32> {
    state().legacy_textures.borrow().get(&texture).copied()
}

pub mod IDirect3DTexture2 {
    use super::*;

    pub const VTABLE_ENTRIES: [&str; 6] = [
        "QueryInterface",
        "AddRef",
        "Release",
        "GetHandle",
        "PaletteChanged",
        "Load",
    ];
    pub static mut VTABLE: u32 = 0;

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, iid: Ptr<GUID>, out: Ptr<u32>) -> DD {
        let Some(surface) = surface_of(this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        query_surface(ctx, surface, iid, out)
    }

    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        surface_of(this).map_or(0, |surface| IDirectDrawSurface::AddRef(ctx, surface))
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        surface_of(this).map_or(0, |surface| IDirectDrawSurface::Release(ctx, surface))
    }

    #[win32_derive::dllexport]
    pub fn GetHandle(ctx: &mut Context, this: u32, _device: u32, out: Ptr<u32>) -> DD {
        let Some(surface) = surface_of(this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if out.write(&mut ctx.memory, surface).is_some() {
            DD::OK
        } else {
            DD::ERR_INVALIDPARAMS
        }
    }

    #[win32_derive::dllexport]
    pub fn PaletteChanged(_ctx: &mut Context, this: u32, _start: u32, _count: u32) -> DD {
        let Some(surface) = surface_of(this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        state().surf.borrow()[&surface].borrow_mut().mark_changed();
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn Load(ctx: &mut Context, this: u32, source: u32) -> DD {
        let (Some(dst), Some(src)) = (surface_of(this), surface_of(source)) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let matching_dimensions = {
            let surfaces = state().surf.borrow();
            let src_surface = surfaces[&src].borrow();
            let dst_surface = surfaces[&dst].borrow();
            src_surface.width == dst_surface.width
                && src_surface.height == dst_surface.height
                && src_surface.bytes_per_pixel == dst_surface.bytes_per_pixel
        };
        if !matching_dimensions {
            return DD::ERR_INVALIDPARAMS;
        }
        super::super::ddraw::blit_copy(ctx, dst, None, src, None, None);
        DD::OK
    }
}
