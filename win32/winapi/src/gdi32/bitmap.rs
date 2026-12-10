use std::sync::Arc;

use runtime::Context;

pub use crate::bitmap_format::Bitmap;
use crate::{
    HANDLE, Ptr,
    gdi32::{self, HDC, Object, State},
    kernel32,
};

impl State {
    pub fn new_bitmap_handle(&mut self, bitmap: Bitmap) -> (HBITMAP, Arc<Bitmap>) {
        let bitmap = Arc::new(bitmap);
        let hbitmap = self.objects.add(Object::Bitmap(bitmap.clone()));
        (hbitmap, bitmap)
    }

    pub fn new_owned_bitmap_handle(&mut self, bitmap: Bitmap) -> HBITMAP {
        let pixels = bitmap.pixels;
        let (handle, _) = self.new_bitmap_handle(bitmap);
        self.owned_bitmap_pixels.insert(handle, pixels);
        handle
    }
}

#[win32_derive::dllexport]
pub fn BitBlt(
    ctx: &mut Context,
    hdc: HDC,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    hdcSrc: HDC,
    x1: i32,
    y1: i32,
    rop: u32, /* ROP_CODE */
) -> bool {
    StretchBlt(ctx, hdc, x, y, cx, cy, hdcSrc, x1, y1, cx, cy, rop)
}

#[win32_derive::dllexport]
pub fn StretchBlt(
    ctx: &mut Context,
    hdcDest: HDC,
    xDest: i32,
    yDest: i32,
    wDest: i32,
    hDest: i32,
    hdcSrc: HDC,
    xSrc: i32,
    ySrc: i32,
    wSrc: i32,
    hSrc: i32,
    rop: u32, /* ROP_CODE */
) -> bool {
    if rop != 0x00cc0020 {
        return false;
    }
    let (source, dest) = {
        let state = gdi32::lock();
        let Some(source) = state.dcs.get(hdcSrc) else {
            return false;
        };
        let Some(dest) = state.dcs.get(hdcDest) else {
            return false;
        };
        (Arc::clone(source.bitmap()), Arc::clone(dest.bitmap()))
    };
    if source.pixels == 0 || dest.pixels == 0 {
        return false;
    }
    let Some(x) = BlitAxis::new(xDest, wDest, xSrc, wSrc, dest.width, source.width) else {
        return true;
    };
    let Some(y) = BlitAxis::new(yDest, hDest, ySrc, hSrc, dest.height, source.height) else {
        return true;
    };

    let source_range = source.pixels_range();
    let dest_range = dest.pixels_range();
    let temporary;
    let (pixels_src, pixels_dst): (&[u8], &mut [u8]) =
        if source_range.start < dest_range.end && dest_range.start < source_range.end {
            temporary = ctx.memory.bytes[source_range].to_vec();
            (&temporary, &mut ctx.memory.bytes[dest_range])
        } else {
            let Ok([source, dest]) = ctx
                .memory
                .bytes
                .get_disjoint_mut([source_range, dest_range])
            else {
                return false;
            };
            (source, dest)
        };

    let mut palette = std::collections::HashMap::new();
    let dest_stride = dest.stride() as usize;
    for row in y.first..y.last {
        let source_row = source.physical_row(y.sample(row) as u32);
        let dest_offset = dest.physical_row(row) as usize * dest_stride;
        let output = &mut pixels_dst[dest_offset..][..dest_stride];
        if dest.is_simple() && wDest == wSrc && wSrc > 0 {
            let column = x.sample(x.first) as u32;
            source.read_pixels(
                pixels_src,
                source_row,
                column,
                column + x.last - x.first,
                &mut output[x.first as usize * 4..],
            );
            continue;
        }
        for column in x.first..x.last {
            let source_column = x.sample(column) as u32;
            let mut color = [0; 4];
            source.read_pixels(
                pixels_src,
                source_row,
                source_column,
                source_column + 1,
                &mut color,
            );
            let [r, g, b, _] = color;
            let column = column as usize;
            match dest.bit_count {
                1 | 4 | 8 => {
                    let index = *palette.entry([r, g, b]).or_insert_with(|| {
                        dest.palette
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, entry)| {
                                let [er, eg, eb] = entry.to_rgb();
                                (i32::from(r) - i32::from(er)).pow(2)
                                    + (i32::from(g) - i32::from(eg)).pow(2)
                                    + (i32::from(b) - i32::from(eb)).pow(2)
                            })
                            .map_or(0, |(index, _)| index as u8)
                    });
                    let bits = dest.bit_count as usize;
                    let shift = 8 - bits - column * bits % 8;
                    let mask = ((1u16 << bits) - 1) as u8;
                    let byte = &mut output[column * bits / 8];
                    *byte = (*byte & !(mask << shift)) | index << shift;
                }
                16 => {
                    let quantize = |channel: u8| u16::from(channel) >> 3;
                    let rgb555 = quantize(r) << 10 | quantize(g) << 5 | quantize(b);
                    output[column * 2..][..2].copy_from_slice(&rgb555.to_le_bytes());
                }
                24 => output[column * 3..][..3].copy_from_slice(&[b, g, r]),
                32 => {
                    if dest.bgr32 {
                        color = [b, g, r, 0];
                    }
                    output[column * 4..][..4].copy_from_slice(&color);
                }
                _ => return false,
            }
        }
    }

    true
}

pub type HBITMAP = HANDLE;

#[win32_derive::dllexport]
pub fn CreateDIBSection(
    ctx: &mut Context,
    _hdc: HDC,
    info: Ptr<u8>,
    color_use: u32,
    bits: Ptr<u32>,
    section: HANDLE,
    offset: u32,
) -> HBITMAP {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
    if bits.addr < 0x1000 || bits.write(&mut ctx.memory, 0).is_none() {
        kernel32::SetLastError(ctx, ERROR_INVALID_PARAMETER);
        return HBITMAP::null();
    }
    if color_use != 0 || !section.is_null() || offset != 0 || info.addr < 0x1000 {
        kernel32::SetLastError(ctx, ERROR_INVALID_PARAMETER);
        return HBITMAP::null();
    }
    let Some((mut bitmap, _)) = ctx
        .memory
        .bytes
        .get(info.addr as usize..)
        .and_then(Bitmap::from_info)
    else {
        kernel32::SetLastError(ctx, ERROR_INVALID_PARAMETER);
        return HBITMAP::null();
    };
    let address = kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, bitmap.pixels_len() as u32);
    let Some(address) = address else {
        kernel32::SetLastError(ctx, ERROR_NOT_ENOUGH_MEMORY);
        return HBITMAP::null();
    };
    bitmap.pixels = address;
    bitmap.dib_section = true;
    bitmap.pixels_mut(&mut ctx.memory).fill(0);
    bits.write(&mut ctx.memory, address).unwrap();
    gdi32::lock().new_owned_bitmap_handle(bitmap)
}

#[win32_derive::dllexport]
pub fn CreateCompatibleBitmap(ctx: &mut Context, _hdc: HDC, cx: i32, cy: i32) -> HBITMAP {
    let w = cx as u32;
    let h = cy as u32;
    let pixels = kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, w * h * 4);
    let bitmap = Bitmap::new_simple(w, h, pixels);
    gdi32::lock().new_bitmap_handle(bitmap).0
}

#[win32_derive::dllexport]
pub fn SetDIBitsToDevice(
    ctx: &mut Context,
    hdc: HDC,
    xDest: u32,
    yDest: u32,
    w: u32,
    h: u32,
    xSrc: u32,
    ySrc: u32,
    StartScan: u32,
    cLines: u32,
    lpvBits: Ptr<u8>,
    lpbmi: Ptr<u8>, /* BITMAPINFO */
    ColorUse: u32,  /* DIB_USAGE */
) -> u32 {
    let (bmp_src, _) = Bitmap::parse(&ctx.memory[lpbmi.addr..]);

    assert_eq!(StartScan, 0);
    assert_eq!(ColorUse, 0); // DIB_RGB_COLORS
    assert_eq!(cLines, h); // why would these ever be different?

    let state = gdi32::lock();
    let dc_dst = state.dcs.get(hdc).unwrap();
    let bmp_dst = &dc_dst.bitmap.1;
    assert!(bmp_dst.is_simple());

    let [pixels_src, pixels_dst] = ctx
        .memory
        .bytes
        .get_disjoint_mut([
            lpvBits.addr as usize..(lpvBits.addr + (h * bmp_src.stride())) as usize,
            bmp_dst.pixels_range(),
        ])
        .unwrap();

    // for i in (0..pixels_src.len()).step_by(bmp_src.stride() as usize) {
    //     log::info!("{:x?}", &pixels_src[i..][..bmp_src.stride() as usize]);
    // }

    for y in 0..h {
        let dst = &mut pixels_dst[((yDest + y) * bmp_dst.stride() + xDest * 4) as usize..];
        let y_src = ySrc + y;
        bmp_src.read_pixels(
            pixels_src,
            if bmp_src.is_bottom_up {
                h - y_src - 1
            } else {
                y_src
            },
            xSrc,
            xSrc + w,
            dst,
        );
    }

    cLines
}

#[win32_derive::dllexport]
pub fn StretchDIBits(
    ctx: &mut Context,
    hdc: HDC,
    x_dest: i32,
    y_dest: i32,
    w_dest: i32,
    h_dest: i32,
    x_src: i32,
    y_src: i32,
    w_src: i32,
    h_src: i32,
    bits: Ptr<u8>,
    info: Ptr<u8>,
    color_use: u32,
    rop: u32,
) -> i32 {
    const GDI_ERROR: i32 = -1;
    if color_use != 0 || rop != 0x00cc0020 {
        return GDI_ERROR;
    }
    let Some(source) = Dib::read(ctx, bits.addr, info.addr) else {
        return GDI_ERROR;
    };
    let Some(dc) = gdi32::lock().dcs.get(hdc).map(|dc| Arc::clone(dc.bitmap())) else {
        return GDI_ERROR;
    };
    if !dc.is_simple() || dc.pixels == 0 {
        return GDI_ERROR;
    }
    let Some(destination) = ctx.memory.bytes.get_mut(dc.pixels_range()) else {
        return GDI_ERROR;
    };
    let Some(x) = BlitAxis::new(x_dest, w_dest, x_src, w_src, dc.width, source.width) else {
        return 0;
    };
    // ySrc is relative to the DIB origin, which is the bottom edge of a bottom-up bitmap.
    let source_y = if source.bottom_up {
        i32::try_from(i64::from(source.height) - i64::from(y_src) - i64::from(h_src)).ok()
    } else {
        Some(y_src)
    };
    let Some(y) = source_y
        .and_then(|start| BlitAxis::new(y_dest, h_dest, start, h_src, dc.height, source.height))
    else {
        return 0;
    };
    for row in y.first..y.last {
        let source_row = y.sample(row);
        let destination = &mut destination[row as usize * dc.stride() as usize..];
        for column in x.first..x.last {
            let dest = &mut destination[column as usize * 4..][..4];
            dest.copy_from_slice(&source.pixel(x.sample(column), source_row));
        }
    }
    i32::try_from(y.last - y.first).unwrap_or(i32::MAX)
}

/// One clipped, optionally mirrored axis of a stretch blit.
struct BlitAxis {
    first: u32,
    last: u32,
    dest_origin: i64,
    dest_extent: i64,
    source_origin: i64,
    source_extent: i64,
}

impl BlitAxis {
    fn new(
        dest: i32,
        dest_extent: i32,
        source: i32,
        source_extent: i32,
        dest_size: u32,
        source_size: u32,
    ) -> Option<Self> {
        let [dest, dest_extent, source, source_extent] =
            [dest, dest_extent, source, source_extent].map(i64::from);
        let end = dest + dest_extent;
        let source_end = source + source_extent;
        let first = dest.min(end).max(0);
        let last = dest.max(end).min(i64::from(dest_size));
        if first >= last
            || source_extent == 0
            || source.min(source_end) < 0
            || source.max(source_end) > i64::from(source_size)
        {
            return None;
        }
        Some(Self {
            first: first as u32,
            last: last as u32,
            dest_origin: dest,
            dest_extent,
            source_origin: source,
            source_extent,
        })
    }

    fn sample(&self, coordinate: u32) -> usize {
        let relative = i64::from(coordinate) - self.dest_origin;
        let (distance, extent) = if self.dest_extent < 0 {
            (-relative - 1, -self.dest_extent)
        } else {
            (relative, self.dest_extent)
        };
        let sample = distance * self.source_extent.abs() / extent;
        let coordinate = if self.source_extent < 0 {
            self.source_origin - sample - 1
        } else {
            self.source_origin + sample
        };
        coordinate as usize
    }
}

struct Dib {
    width: u32,
    height: u32,
    stride: usize,
    bit_count: u16,
    bottom_up: bool,
    palette: Vec<[u8; 4]>,
    data: Vec<u8>,
}

impl Dib {
    fn read(ctx: &Context, bits: u32, info: u32) -> Option<Self> {
        use crate::bitmap_format::BITMAPINFOHEADER;
        use zerocopy::FromBytes;

        let bytes = ctx.memory.bytes.get(info as usize..)?;
        let (header, _) = BITMAPINFOHEADER::read_from_prefix(bytes).ok()?;
        if header.biSize < 40
            || header.biWidth == 0
            || header.biWidth > i32::MAX as u32
            || header.biHeight == 0
            || header.biPlanes != 1
            || header.biCompression != 0
            || !matches!(header.biBitCount, 1 | 4 | 8 | 16 | 24 | 32)
        {
            return None;
        }
        let height = (header.biHeight as i32).unsigned_abs();
        let stride = header.stride();
        let start = bits as usize;
        let end = start.checked_add(stride.checked_mul(height as usize)?)?;
        let data = ctx.memory.bytes.get(start..end)?.to_vec();
        let palette = if header.biBitCount <= 8 {
            let max = 1 << header.biBitCount;
            let colors = if header.biClrUsed == 0 {
                max
            } else {
                header.biClrUsed.min(max)
            };
            let start = header.biSize as usize;
            let end = start.checked_add(colors as usize * 4)?;
            bytes
                .get(start..end)?
                .chunks_exact(4)
                .map(|p| [p[2], p[1], p[0], 255])
                .collect()
        } else {
            Vec::new()
        };
        Some(Self {
            width: header.biWidth,
            height,
            stride,
            bit_count: header.biBitCount,
            bottom_up: header.is_bottom_up(),
            palette,
            data,
        })
    }

    fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        let row = if self.bottom_up {
            self.height as usize - 1 - y
        } else {
            y
        };
        let row = &self.data[row * self.stride..];
        let index = match self.bit_count {
            1 => (row[x / 8] >> (7 - x % 8)) & 1,
            4 => (row[x / 2] >> (4 * (1 - x % 2))) & 15,
            8 => row[x],
            16 => {
                let value = u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]);
                let scale = |word: u16| ((word & 31) * 255 / 31) as u8;
                return [scale(value >> 10), scale(value >> 5), scale(value), 255];
            }
            24 | 32 => {
                let index = x * (self.bit_count / 8) as usize;
                return [row[index + 2], row[index + 1], row[index], 255];
            }
            _ => unreachable!(),
        };
        self.palette
            .get(index as usize)
            .copied()
            .unwrap_or([0, 0, 0, 255])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blit_axis_preserves_sampling_when_clipped_and_mirrored() {
        let axis = BlitAxis::new(-2, 8, 0, 4, 4, 4).unwrap();
        assert_eq!((axis.first, axis.last), (0, 4));
        assert_eq!(
            (0..4).map(|x| axis.sample(x)).collect::<Vec<_>>(),
            [1, 1, 2, 2]
        );
        let mirror = BlitAxis::new(4, -4, 0, 4, 4, 4).unwrap();
        assert_eq!(
            (0..4).map(|x| mirror.sample(x)).collect::<Vec<_>>(),
            [3, 2, 1, 0]
        );
    }

    #[test]
    fn bottom_up_dib_converts_bgr_to_rgba() {
        let dib = Dib {
            width: 1,
            height: 2,
            stride: 4,
            bit_count: 24,
            bottom_up: true,
            palette: Vec::new(),
            data: vec![255, 0, 0, 0, 0, 0, 255, 0],
        };
        assert_eq!(dib.pixel(0, 0), [255, 0, 0, 255]);
        assert_eq!(dib.pixel(0, 1), [0, 0, 255, 255]);
    }
}
