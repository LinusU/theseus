use runtime::*;

use super::*;
use crate::{Ptr, dllexport::win32flags, gdi32, handle::HANDLE, kernel32, stub};

#[win32_derive::dllexport]
pub fn LoadIconA(_ctx: &mut Context, _hInstance: HINSTANCE, _lpIconName: Ptr<u8>) -> HICON {
    stub!(0)
}

#[derive(Debug, PartialEq, Eq, win32_derive::ABIEnum)]
pub enum IMAGE {
    BITMAP = 0,
    ICON = 1,
    CURSOR = 2,
}

win32flags! {
    pub struct LR {
        // TODO: add flags
    }
}

fn is_intresource(x: u32) -> bool {
    x >> 16 == 0
}

#[win32_derive::dllexport]
pub fn LoadImageA(
    ctx: &mut Context,
    hInst: HINSTANCE,
    name: Ptr<u8>,
    typ: IMAGE,
    cx: u32,
    cy: u32,
    fuLoad: LR,
) -> HANDLE {
    assert!(is_intresource(name.addr));
    let name = exe::ResourceName::Id(name.addr);

    assert!(typ == IMAGE::BITMAP);
    let typ = exe::ResourceName::Id(match typ {
        IMAGE::CURSOR => exe::RT::CURSOR,
        IMAGE::BITMAP => exe::RT::BITMAP,
        IMAGE::ICON => exe::RT::ICON,
    } as u32);

    // assert!(cx == 0);
    // assert!(cy == 0);
    assert!(fuLoad.is_empty());

    let Some(buf) = kernel32::lock().find_module_resource(ctx, hInst, typ, name) else {
        log::warn!("LoadImage: resource not found");
        return HANDLE::null();
    };
    let (mut bitmap, pixels) = gdi32::Bitmap::parse(buf);
    assert_eq!(bitmap.width, cx);
    assert_eq!(bitmap.height, cy);

    let pixels = unsafe { pixels.as_ptr().offset_from_unsigned(ctx.memory.as_ptr()) };
    bitmap.pixels = pixels as u32;

    gdi32::lock().new_bitmap_handle(bitmap).0
}

pub type HICON = u32;
pub type HMENU = u32;

const RT_ACCELERATOR: u32 = 9;

fn load_accelerator_table(ctx: &mut Context, module: HINSTANCE, resource: u32) -> HACCEL {
    if resource == 0 {
        return 0;
    }
    let size = kernel32::SizeofResource(ctx, module, resource);
    state().accelerators.borrow_mut().insert(resource, size);
    resource
}

#[win32_derive::dllexport]
pub fn LoadAcceleratorsA(ctx: &mut Context, module: HINSTANCE, name: Ptr<u8>) -> HACCEL {
    let resource = kernel32::FindResourceA(ctx, module, name, Ptr::new(RT_ACCELERATOR));
    load_accelerator_table(ctx, module, resource)
}

#[win32_derive::dllexport]
pub fn LoadAcceleratorsW(ctx: &mut Context, module: HINSTANCE, name: Ptr<u16>) -> HACCEL {
    let resource = kernel32::FindResourceW(ctx, module, name, Ptr::new(RT_ACCELERATOR));
    load_accelerator_table(ctx, module, resource)
}

#[win32_derive::dllexport]
pub fn LoadIconW(
    _ctx: &mut Context,
    _hInstance: HINSTANCE,
    _lpIconName: Ptr<u16>, /* WSTR */
) -> HICON {
    stub!(0)
}

#[win32_derive::dllexport]
pub fn LoadMenuW(
    _ctx: &mut Context,
    _hInstance: HINSTANCE,
    _lpMenuName: Ptr<u16>, /* WSTR */
) -> HMENU {
    stub!(0)
}

fn find_string(ctx: &Context, module: HINSTANCE, uID: u32) -> Option<&[u8]> {
    // Strings are stored as blocks of 16 consecutive strings.
    let (resource_id, index) = ((uID >> 4) + 1, uID & 0xF);

    let mut block = kernel32::lock().find_module_resource(
        ctx,
        module,
        exe::ResourceName::Id(exe::RT::STRING as u32),
        exe::ResourceName::Id(resource_id),
    )?;

    use zerocopy::FromBytes;
    // Each block is a sequence of two byte length-prefixed strings.
    // Iterate through them to find the requested index.
    for i in 0.. {
        let (len, rest) = <u16>::read_from_prefix(block).ok()?;
        let (cur, next) = rest.split_at_checked(len as usize * 2)?;
        if i == index {
            return Some(cur);
        }
        block = next;
    }
    unreachable!()
}

#[win32_derive::dllexport]
pub fn LoadStringW(
    ctx: &mut Context,
    module: HINSTANCE,
    id: u32,
    buffer: Ptr<u16>,
    capacity: i32,
) -> i32 {
    if capacity < 0 || buffer.addr == 0 {
        return 0;
    }
    let Some(bytes) = find_string(ctx, module, id) else {
        return 0;
    };
    if capacity == 0 {
        let length = bytes.len() as i32 / 2;
        let address = (bytes.as_ptr() as usize - ctx.memory.as_ptr() as usize) as u32;
        Ptr::<u32>::new(buffer.addr).write(&mut ctx.memory, address);
        return length;
    }
    let words = bytes
        .chunks_exact(2)
        .take(capacity as usize - 1)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect::<Vec<_>>();
    for (index, word) in words.iter().copied().chain([0]).enumerate() {
        ctx.memory.write(buffer.addr + 2 * index as u32, word);
    }
    words.len() as i32
}

#[win32_derive::dllexport]
pub fn LoadStringA(
    ctx: &mut Context,
    module: HINSTANCE,
    id: u32,
    buffer: Ptr<u8>,
    capacity: i32,
) -> i32 {
    if capacity <= 0 || buffer.addr == 0 {
        return 0;
    }
    let Some(bytes) = find_string(ctx, module, id) else {
        return 0;
    };
    let mut text = char::decode_utf16(
        bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]])),
    )
    .take(capacity as usize - 1)
    .map(|ch| {
        ch.ok()
            .and_then(|ch| u8::try_from(u32::from(ch)).ok())
            .unwrap_or(b'?')
    })
    .collect::<Vec<_>>();
    let length = text.len() as i32;
    text.push(0);
    ctx.memory[buffer.addr..][..text.len()].copy_from_slice(&text);
    length
}
