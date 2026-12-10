use runtime::Context;

use super::{DD, GUID, state};
use crate::{
    Ptr, RECT, kernel32,
    user32::{self, HWND},
};

pub(super) struct Clipper {
    refs: u32,
    hwnd: HWND,
    changed: bool,
}

#[win32_derive::dllexport]
pub fn DirectDrawCreateClipper(ctx: &mut Context, flags: u32, out: Ptr<u32>, outer: u32) -> DD {
    if flags != 0 || outer != 0 || out.addr < 0x1000 {
        return DD::ERR_INVALIDPARAMS;
    }
    let address = kernel32::lock().process_heap.alloc(&mut ctx.memory, 4);
    ctx.memory
        .write(address, unsafe { IDirectDrawClipper::VTABLE });
    state().clippers.borrow_mut().insert(
        address,
        Clipper {
            refs: 1,
            hwnd: HWND::null(),
            changed: false,
        },
    );
    out.write(&mut ctx.memory, address);
    DD::OK
}

pub(super) fn get_surface_clipper(ctx: &mut Context, surface: u32, out: Ptr<u32>) -> DD {
    let surfaces = state().surf.borrow();
    let Some(surface) = surfaces.get(&surface) else {
        return DD::ERR_INVALIDPARAMS;
    };
    let clipper = surface.borrow().clipper;
    if out.write(&mut ctx.memory, clipper).is_none() {
        return DD::ERR_INVALIDPARAMS;
    }
    if clipper == 0 {
        return DD::ERR_NOCLIPPERATTACHED;
    }
    IDirectDrawClipper::AddRef(ctx, clipper);
    DD::OK
}

pub(super) fn set_surface_clipper(ctx: &mut Context, surface: u32, clipper: u32) -> DD {
    let surfaces = state().surf.borrow();
    let Some(surface) = surfaces.get(&surface) else {
        return DD::ERR_INVALIDPARAMS;
    };
    if clipper != 0 && IDirectDrawClipper::AddRef(ctx, clipper) == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let previous = std::mem::replace(&mut surface.borrow_mut().clipper, clipper);
    if previous != 0 {
        IDirectDrawClipper::Release(ctx, previous);
    }
    DD::OK
}

pub(super) fn clipper_window_origin(address: u32) -> Option<crate::POINT> {
    let hwnd = state().clippers.borrow().get(&address)?.hwnd;
    user32::window_origin(hwnd)
}

pub mod IDirectDrawClipper {
    use super::*;

    pub static mut VTABLE: u32 = 0;
    pub const VTABLE_ENTRIES: [&str; 9] = [
        "QueryInterface",
        "AddRef",
        "Release",
        "GetClipList",
        "GetHWnd",
        "Initialize",
        "IsClipListChanged",
        "SetClipList",
        "SetHWnd",
    ];

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, iid: Ptr<GUID>, out: Ptr<u32>) -> DD {
        const IID_CLIPPER: GUID = GUID::new(
            0x6c14db85,
            0xa733,
            0x11ce,
            [0xa5, 0x21, 0, 0x20, 0xaf, 0x0b, 0xe5, 0x60],
        );
        let Some(iid) = iid.read(&ctx.memory) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if out.write(&mut ctx.memory, 0).is_none() {
            return DD::ERR_INVALIDPARAMS;
        }
        if iid != IID_CLIPPER && iid != super::super::d3d7::IID_IUNKNOWN {
            return DD::E_NOINTERFACE;
        }
        if AddRef(ctx, this) == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        out.write(&mut ctx.memory, this);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        let mut clippers = state().clippers.borrow_mut();
        let Some(clipper) = clippers.get_mut(&this) else {
            return 0;
        };
        clipper.refs += 1;
        clipper.refs
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let mut clippers = state().clippers.borrow_mut();
        let Some(clipper) = clippers.get_mut(&this) else {
            return 0;
        };
        clipper.refs -= 1;
        if clipper.refs != 0 {
            return clipper.refs;
        }
        clippers.remove(&this);
        kernel32::lock().process_heap.free(&mut ctx.memory, this);
        0
    }

    #[win32_derive::dllexport]
    pub fn GetClipList(
        ctx: &mut Context,
        this: u32,
        limit: Ptr<RECT>,
        out: Ptr<u8>,
        size: Ptr<u32>,
    ) -> DD {
        let Some(origin) = clipper_window_origin(this) else {
            return DD::ERR_NOCLIPLIST;
        };
        let Some(window) = user32::state().window.borrow().clone() else {
            return DD::ERR_NOCLIPLIST;
        };
        let mut rect = window.borrow().rect().add(origin);
        if limit.addr != 0
            && let Some(limit) = limit.read(&ctx.memory)
        {
            rect = rect.clip(&limit);
        }
        let count = u32::from(rect.left < rect.right && rect.top < rect.bottom);
        let required = 32 + 16 * count;
        let Some(capacity) = size.read(&ctx.memory) else {
            return DD::ERR_INVALIDPARAMS;
        };
        size.write(&mut ctx.memory, required);
        if out.addr == 0 {
            return DD::OK;
        }
        if capacity < required {
            return DD::ERR_REGIONTOOSMALL;
        }
        ctx.memory.write(out.addr, [32, 1, count, 16 * count]);
        ctx.memory.write(
            out.addr + 16,
            if count > 0 { rect } else { RECT::default() },
        );
        if count > 0 {
            ctx.memory.write(out.addr + 32, rect);
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetHWnd(ctx: &mut Context, this: u32, out: Ptr<u32>) -> DD {
        let clippers = state().clippers.borrow();
        let Some(clipper) = clippers.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if out.write(&mut ctx.memory, clipper.hwnd.to_raw()).is_some() {
            DD::OK
        } else {
            DD::ERR_INVALIDPARAMS
        }
    }

    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, _this: u32, _directdraw: u32, _flags: u32) -> DD {
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn IsClipListChanged(ctx: &mut Context, this: u32, out: Ptr<u32>) -> DD {
        let mut clippers = state().clippers.borrow_mut();
        let Some(clipper) = clippers.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if out
            .write(&mut ctx.memory, u32::from(clipper.changed))
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        clipper.changed = false;
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetClipList(_ctx: &mut Context, this: u32, _list: Ptr<u8>, _flags: u32) -> DD {
        if clipper_window_origin(this).is_some() {
            DD::ERR_CLIPPERISUSINGHWND
        } else {
            DD::ERR_UNSUPPORTED
        }
    }

    #[win32_derive::dllexport]
    pub fn SetHWnd(ctx: &mut Context, this: u32, flags: u32, hwnd: HWND) -> DD {
        if flags != 0 || (!hwnd.is_null() && !user32::IsWindow(ctx, hwnd)) {
            return DD::ERR_INVALIDPARAMS;
        }
        let mut clippers = state().clippers.borrow_mut();
        let Some(clipper) = clippers.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        clipper.changed |= clipper.hwnd != hwnd;
        clipper.hwnd = hwnd;
        DD::OK
    }
}
