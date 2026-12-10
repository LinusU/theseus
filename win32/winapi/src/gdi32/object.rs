use std::sync::Arc;

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, Bitmap, COLORREF, HDC, HGDIOBJ, HPEN},
};

#[derive(Debug, Clone)]
pub struct Brush(pub COLORREF);

#[derive(Debug, Clone)]
pub struct Pen(pub COLORREF);

#[win32_derive::dllexport]
pub fn CreatePen(
    _ctx: &mut Context,
    iStyle: u32, /* PEN_STYLE */
    cWidth: i32,
    color: COLORREF,
) -> HPEN {
    assert_eq!(iStyle, 0); // PS_SOLID
    assert_eq!(cWidth, 1);
    let pen = Pen(color);
    gdi32::lock().objects.add(Object::Pen(pen))
}

pub enum Object {
    Bitmap(Arc<Bitmap>),
    Brush(Brush),
    Pen(Pen),
}

impl Object {
    pub fn unwrap_brush(&self) -> Brush {
        let Object::Brush(brush) = self else { panic!() };
        brush.clone()
    }
}

#[repr(C)]
#[derive(zerocopy::Immutable, zerocopy::IntoBytes)]
pub struct BITMAP {
    bmType: u32,
    bmWidth: u32,
    bmHeight: u32,
    bmWidthBytes: u32,
    bmPlanes: u16,
    bmBitsPixel: u16,
    bmBits: u32,
}

#[repr(C)]
#[derive(zerocopy::Immutable, zerocopy::IntoBytes)]
struct DIBSECTION {
    bitmap: BITMAP,
    header: crate::bitmap_format::BITMAPINFOHEADER,
    masks: [u32; 3],
    section: u32,
    offset: u32,
}

#[win32_derive::dllexport]
pub fn GetObjectA(ctx: &mut Context, handle: HGDIOBJ, size: i32, out: Ptr<u8>) -> u32 {
    let state = gdi32::lock();
    let Some(Object::Bitmap(bitmap)) = state.objects.get(handle) else {
        return 0;
    };
    let bitmap_size = std::mem::size_of::<BITMAP>() as u32;
    let section_size = std::mem::size_of::<DIBSECTION>() as u32;
    if out.addr == 0 {
        return if bitmap.dib_section {
            section_size
        } else {
            bitmap_size
        };
    }
    if size < bitmap_size as i32 || out.addr < 0x1000 || !out.addr.is_multiple_of(4) {
        return 0;
    }

    let fields = BITMAP {
        bmType: 0,
        bmWidth: bitmap.width,
        bmHeight: bitmap.height,
        bmWidthBytes: bitmap.stride(),
        bmPlanes: 1,
        bmBitsPixel: bitmap.bit_count as u16,
        bmBits: if bitmap.dib_section { bitmap.pixels } else { 0 },
    };
    if bitmap.dib_section && size >= section_size as i32 {
        let section = DIBSECTION {
            bitmap: fields,
            header: crate::bitmap_format::BITMAPINFOHEADER {
                biSize: 40,
                biWidth: bitmap.width,
                biHeight: if bitmap.is_bottom_up {
                    bitmap.height
                } else {
                    bitmap.height.wrapping_neg()
                },
                biPlanes: 1,
                biBitCount: bitmap.bit_count as u16,
                biCompression: 0,
                biSizeImage: bitmap.pixels_len() as u32,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: bitmap.palette.len() as u32,
                biClrImportant: 0,
            },
            masks: [0; 3],
            section: 0,
            offset: 0,
        };
        return Ptr::new(out.addr)
            .write(&mut ctx.memory, section)
            .map_or(0, |()| section_size);
    }
    Ptr::new(out.addr)
        .write(&mut ctx.memory, fields)
        .map_or(0, |()| bitmap_size)
}

#[derive(Debug, win32_derive::ABIEnum)]
pub enum GetStockObjectArg {
    WHITE_BRUSH = 0,
    LTGRAY_BRUSH = 1,
    GRAY_BRUSH = 2,
    DKGRAY_BRUSH = 3,
    BLACK_BRUSH = 4,
    NULL_BRUSH = 5,
    WHITE_PEN = 6,
    BLACK_PEN = 7,
    NULL_PEN = 8,
    OEM_FIXED_FONT = 10,
    ANSI_FIXED_FONT = 11,
    ANSI_VAR_FONT = 12,
    SYSTEM_FONT = 13,
    DEVICE_DEFAULT_FONT = 14,
    DEFAULT_PALETTE = 15,
    SYSTEM_FIXED_FONT = 16,
    DEFAULT_GUI_FONT = 17,
    DC_BRUSH = 18,
    DC_PEN = 19,
}

#[win32_derive::dllexport]
pub fn GetStockObject(_ctx: &mut Context, i: GetStockObjectArg) -> HGDIOBJ {
    use GetStockObjectArg::*;
    let object = match i {
        LTGRAY_BRUSH => Object::Brush(Brush(COLORREF::from_rgb(0xc0, 0xc0, 0xc0))),
        BLACK_BRUSH => Object::Brush(Brush(COLORREF::from_rgb(0x00, 0x00, 0x00))),
        _ => todo!("{:?}", i),
    };
    gdi32::lock().objects.add(object)
}

#[win32_derive::dllexport]
pub fn SelectObject(_ctx: &mut Context, hdc: HDC, h: HGDIOBJ) -> HGDIOBJ {
    if h.is_null_or_invalid() {
        log::warn!("SelectObject: ignoring null select, likely from a prior stub");
        return HGDIOBJ::null();
    }
    let state = &mut *gdi32::lock();
    let dc = state.dcs.get_mut(hdc).unwrap();
    let object = state.objects.get(h).unwrap();
    match object {
        Object::Bitmap(bitmap) => {
            let prev = dc.bitmap.0;
            dc.bitmap = (h, bitmap.clone());
            prev
        }
        Object::Pen(pen) => {
            let prev = dc.pen.0;
            dc.pen = (h, pen.clone());
            prev
        }
        _ => todo!(),
    }
}
