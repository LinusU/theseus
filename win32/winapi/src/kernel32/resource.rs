use runtime::Context;
use widestring::U16String;

use crate::{
    Ptr,
    kernel32::{self, HMODULE, State},
};

pub type HRSRC = u32;
pub type HGLOBAL = u32;

fn is_intresource(x: u32) -> bool {
    x >> 16 == 0
}

pub fn register_resource_directory(module: HMODULE, range: std::ops::Range<u32>) {
    kernel32::lock().dll_resources.insert(module, range);
}

impl State {
    pub fn find_module_resource<'ctx>(
        &self,
        ctx: &'ctx Context,
        module: HMODULE,
        typ: exe::ResourceName,
        name: exe::ResourceName,
    ) -> Option<&'ctx [u8]> {
        let base = if module == 0 { self.image_base } else { module };
        let resources = if base == self.image_base {
            &self.resources
        } else {
            self.dll_resources.get(&base)?
        };
        let section = ctx
            .memory
            .bytes
            .get(resources.start as usize..resources.end as usize)?;
        if section.len() < 16 {
            return None;
        }
        let span = exe::find_resource(section, typ, name)?;
        let start = base.checked_add(span.start)? as usize;
        let end = base.checked_add(span.end)? as usize;
        ctx.memory.bytes.get(start..end)
    }
}

fn find_resource(ctx: &mut Context, module: HMODULE, name: u32, typ: u32, wide: bool) -> HRSRC {
    fn decode(ctx: &Context, value: u32, wide: bool) -> U16String {
        if wide {
            ctx.memory.read_wstr(value)
        } else {
            U16String::from_str(&ctx.memory.read_str(value))
        }
    }
    let (name_buf, typ_buf);
    let name = if is_intresource(name) {
        exe::ResourceName::Id(name)
    } else {
        name_buf = decode(ctx, name, wide);
        exe::ResourceName::Name(&name_buf)
    };
    let typ = if is_intresource(typ) {
        exe::ResourceName::Id(typ)
    } else {
        typ_buf = decode(ctx, typ, wide);
        exe::ResourceName::Name(&typ_buf)
    };
    let mut state = kernel32::lock();
    let module = if module == 0 {
        state.image_base
    } else {
        module
    };
    let Some(buf) = state.find_module_resource(ctx, module, typ, name) else {
        kernel32::SetLastError(ctx, 1814); // ERROR_RESOURCE_NAME_NOT_FOUND
        return 0;
    };
    let address = (buf.as_ptr() as usize - ctx.memory.as_ptr() as usize) as u32;
    state
        .resource_sizes
        .insert((module, address), buf.len() as u32);
    address
}

#[win32_derive::dllexport]
pub fn FindResourceA(ctx: &mut Context, module: HMODULE, name: Ptr<u8>, typ: Ptr<u8>) -> HRSRC {
    find_resource(ctx, module, name.addr, typ.addr, false)
}

#[win32_derive::dllexport]
pub fn FindResourceW(ctx: &mut Context, module: HMODULE, name: Ptr<u16>, typ: Ptr<u16>) -> HRSRC {
    find_resource(ctx, module, name.addr, typ.addr, true)
}

#[win32_derive::dllexport]
pub fn SizeofResource(ctx: &mut Context, module: HMODULE, res: HRSRC) -> u32 {
    let state = kernel32::lock();
    let module = if module == 0 {
        state.image_base
    } else {
        module
    };
    if let Some(size) = state.resource_sizes.get(&(module, res)) {
        *size
    } else {
        kernel32::SetLastError(ctx, 1814); // ERROR_RESOURCE_NAME_NOT_FOUND
        0
    }
}

#[win32_derive::dllexport]
pub fn LoadResource(_ctx: &mut Context, _hModule: HMODULE, hResInfo: HRSRC) -> HGLOBAL {
    hResInfo
}

#[win32_derive::dllexport]
pub fn LockResource(_ctx: &mut Context, hResData: HGLOBAL) -> u32 {
    hResData
}

#[win32_derive::dllexport]
pub fn FreeResource(_ctx: &mut Context, _hResData: HGLOBAL) -> bool {
    // Win32 keeps resources mapped until their module unloads.
    false
}
