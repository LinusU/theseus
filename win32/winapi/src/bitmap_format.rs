//! The bitmap file/memory format and pixel buffers.

use zerocopy::FromBytes;

use crate::{FromABIParam, gdi32::COLORREF};

#[derive(Debug, Eq, PartialEq, win32_derive::ABIEnum)]
pub enum BI {
    RGB = 0,
    RLE8 = 1,
    RLE4 = 2,
    BITFIELDS = 3,
    JPEG = 4,
    PNG = 5,
}

#[repr(C)]
#[derive(Debug, Clone)]
pub struct BITMAPFILEHEADER {
    pub bfType: u16,
    pub bfSize: u32,
    pub bfReserved1: u16,
    pub bfReserved2: u16,
    pub bfOffBits: u32,
}

#[repr(C)]
#[derive(Debug, Clone, zerocopy::FromBytes)]
pub struct BITMAPCOREHEADER {
    pub bcSize: u32,
    pub bcWidth: u16,
    pub bcHeight: u16,
    pub bcPlanes: u16,
    pub bcBitCount: u16,
}
impl BITMAPCOREHEADER {
    pub fn stride(&self) -> usize {
        // Bitmap row stride is padded out to 4 bytes per row.
        ((((self.bcWidth * self.bcBitCount) as usize) + 31) & !31) >> 3
    }
}

#[repr(C)]
#[derive(Debug, Clone, zerocopy::FromBytes, zerocopy::Immutable, zerocopy::IntoBytes)]
pub struct BITMAPINFOHEADER {
    pub biSize: u32,
    pub biWidth: u32,
    pub biHeight: u32,
    pub biPlanes: u16,
    pub biBitCount: u16,
    pub biCompression: u32,
    pub biSizeImage: u32,
    pub biXPelsPerMeter: u32,
    pub biYPelsPerMeter: u32,
    pub biClrUsed: u32,
    pub biClrImportant: u32,
}

impl BITMAPINFOHEADER {
    pub fn width(&self) -> u32 {
        self.biWidth
    }

    pub fn stride(&self) -> usize {
        // Bitmap row stride is padded out to 4 bytes per row.
        (((self.biWidth as usize * self.biBitCount as usize) + 31) & !31) >> 3
    }

    pub fn height(&self) -> u32 {
        // Height is negative if top-down DIB.
        (self.biHeight as i32).abs() as u32
    }

    pub fn is_bottom_up(&self) -> bool {
        (self.biHeight as i32) > 0
    }

    pub fn compression(&self) -> BI {
        BI::from_abi(self.biCompression)
    }
}

pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub is_bottom_up: bool,
    pub bit_count: u8,
    pub bgr32: bool,
    pub dib_section: bool,
    pub palette: Box<[COLORREF]>,
    pub pixels: u32,
}

impl std::fmt::Debug for Bitmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Bitmap {{ {w}x{h} {bpp}bpp bottom_up:{is_bottom_up} palette:{entries} pixels:{pixels:0x} }}",
            w = self.width,
            h = self.height,
            bpp = self.bit_count,
            is_bottom_up = self.is_bottom_up,
            entries = self.palette.len(),
            pixels = self.pixels,
        )
    }
}

impl Bitmap {
    /// A "simple" bitmap is RGBA top-down.
    pub fn new_simple(width: u32, height: u32, pixels: u32) -> Self {
        Self {
            width,
            height,
            is_bottom_up: false,
            bit_count: 32,
            bgr32: false,
            dib_section: false,
            palette: Box::new([]),
            pixels,
        }
    }

    pub fn is_simple(&self) -> bool {
        !self.is_bottom_up && self.bit_count == 32 && !self.bgr32
    }

    pub fn physical_row(&self, y: u32) -> u32 {
        if self.is_bottom_up {
            self.height - 1 - y
        } else {
            y
        }
    }

    pub fn stride(&self) -> u32 {
        // Bitmap row stride is padded out to 4 bytes per row.
        (((self.width * self.bit_count as u32) + 31) & !31) / 8
    }

    pub fn pixels_len(&self) -> usize {
        (self.height * self.stride()) as usize
    }

    pub fn pixels_range(&self) -> std::ops::Range<usize> {
        self.pixels as usize..self.pixels as usize + self.pixels_len()
    }

    pub fn pixels_mut<'a>(&self, memory: &'a mut runtime::Memory) -> &'a mut [u8] {
        &mut memory.bytes[self.pixels_range()]
    }

    pub fn from_info(buf: &[u8]) -> Option<(Self, &[u8])> {
        let (header, pixels) = BITMAPINFOHEADER::read_from_prefix(buf).ok()?;
        if header.biSize != 40
            || header.biWidth == 0
            || header.biWidth > i32::MAX as u32
            || header.biHeight == 0
            || header.biHeight == i32::MIN as u32
            || header.biPlanes != 1
            || header.biCompression != BI::RGB as u32
            || !matches!(header.biBitCount, 1 | 4 | 8 | 16 | 24 | 32)
        {
            return None;
        }
        let bits = u32::from(header.biBitCount);
        let stride = header.biWidth.checked_mul(bits)?.checked_add(31)? & !31;
        (stride / 8).checked_mul(header.height())?;
        let colors = if bits <= 8 { 1 << bits } else { 0 };
        let palette_len = if colors == 0 || header.biClrUsed == 0 {
            colors
        } else {
            header.biClrUsed
        };
        if palette_len > colors {
            return None;
        }
        let (palette, pixels) =
            <[[u8; 4]]>::ref_from_prefix_with_elems(pixels, palette_len as usize).ok()?;
        let palette = palette
            .iter()
            .map(|&[b, g, r, _]| COLORREF::from_rgb(r, g, b))
            .collect();
        Some((
            Self {
                width: header.biWidth,
                height: header.height(),
                is_bottom_up: header.is_bottom_up(),
                bit_count: bits as u8,
                bgr32: bits == 32,
                dib_section: false,
                palette,
                pixels: 0,
            },
            pixels,
        ))
    }

    pub fn from_file(buf: &[u8]) -> Option<(Self, &[u8])> {
        if buf.get(..2)? != b"BM" {
            return None;
        }
        let offset = u32::from_le_bytes(buf.get(10..14)?.try_into().ok()?) as usize;
        let (bitmap, after_header) = Self::from_info(buf.get(14..)?)?;
        if offset < buf.len() - after_header.len() {
            return None;
        }
        let pixels = buf.get(offset..offset.checked_add(bitmap.pixels_len())?)?;
        Some((bitmap, pixels))
    }

    // TODO: when parsing a bitmap from memory it's unclear how much memory we'll need
    // to read until we've read the bitmap header.  This means the caller cannot know how
    // big of a slice to provide.
    pub fn parse(buf: &[u8]) -> (Self, &[u8]) {
        use zerocopy::FromBytes;
        let (header_size, _) = <u32>::read_from_prefix(buf).unwrap();
        match header_size {
            12 => {
                let (header, rest) = BITMAPCOREHEADER::read_from_prefix(buf).unwrap();
                Self::parseBMPv2(&header, rest)
            }
            40 => {
                let (bitmap, pixels) = Self::from_info(buf).expect("unsupported bitmap info");
                let len = bitmap.pixels_len();
                (bitmap, &pixels[..len])
            }
            _ => unimplemented!("unimplemented bitmap header size {}", header_size),
        }
    }

    /// buf is the bytes following the header.
    fn parseBMPv2<'a>(header: &BITMAPCOREHEADER, buf: &'a [u8]) -> (Self, &'a [u8]) {
        let palette_len = if header.bcBitCount <= 8 {
            2usize.pow(header.bcBitCount as u32)
        } else {
            todo!();
        };
        let (palette, buf) = <[[u8; 3]]>::ref_from_prefix_with_elems(buf, palette_len).unwrap(); // RGBTRIPLE
        let palette = palette
            .into_iter()
            .map(|&[b, g, r]| COLORREF::from_rgb(r, g, b))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let pixels = &buf[..(header.bcHeight as usize * header.stride())];
        let bitmap = Bitmap {
            width: header.bcWidth as u32,
            height: header.bcHeight as u32,
            is_bottom_up: true, // MSDN: "BITMAPCOREHEADER bitmaps cannot be top-down bitmaps"
            bit_count: header.bcBitCount as u8,
            bgr32: false,
            dib_section: false,
            palette,
            pixels: 0,
        };
        (bitmap, pixels)
    }

    pub fn read_pixels(&self, pixels: &[u8], y: u32, x1: u32, x2: u32, dst: &mut [u8]) {
        match self.bit_count {
            32 => {
                let len = ((x2 - x1) * 4) as usize;
                let source = &pixels[(y * self.stride() + x1 * 4) as usize..][..len];
                dst[..len].copy_from_slice(source);
                if self.bgr32 {
                    for pixel in dst[..len].chunks_exact_mut(4) {
                        pixel.swap(0, 2);
                        pixel[3] = 255;
                    }
                }
            }
            24 => {
                let row = &pixels[(y * self.stride() + x1 * 3) as usize..];
                for (src, dst) in row
                    .chunks_exact(3)
                    .zip(dst.chunks_exact_mut(4))
                    .take((x2 - x1) as usize)
                {
                    dst.copy_from_slice(&[src[2], src[1], src[0], 255]);
                }
            }
            16 => {
                let row = &pixels[(y * self.stride() + x1 * 2) as usize..];
                for (src, dst) in row
                    .chunks_exact(2)
                    .zip(dst.chunks_exact_mut(4))
                    .take((x2 - x1) as usize)
                {
                    let pixel = u16::from_le_bytes([src[0], src[1]]);
                    let expand = |shift: u32| (((pixel >> shift) & 31u16) * 255 / 31) as u8;
                    dst.copy_from_slice(&[expand(10), expand(5), expand(0), 255]);
                }
            }
            8 => {
                let src = &pixels[(y * self.stride()) as usize..];
                for (srci, dsti) in (x1..x2).zip((0..).step_by(4)) {
                    let color = self
                        .palette
                        .get(src[srci as usize] as usize)
                        .copied()
                        .unwrap_or_default();
                    dst[dsti..][..4].copy_from_slice(&color.to_pixel());
                }
            }
            4 => {
                let src = &pixels[(y * self.stride()) as usize..];
                for (srci, dsti) in (x1..x2).zip((0..).step_by(4)) {
                    let color = self
                        .palette
                        .get(if srci % 2 == 0 {
                            src[(srci / 2) as usize] >> 4
                        } else {
                            src[(srci / 2) as usize] & 0xf
                        } as usize)
                        .copied()
                        .unwrap_or_default();
                    dst[dsti..][..4].copy_from_slice(&color.to_pixel());
                }
            }
            1 => {
                let src = &pixels[(y * self.stride()) as usize..];
                for (x, dst) in (x1..x2).zip(dst.chunks_exact_mut(4)) {
                    let index = (src[(x / 8) as usize] >> (7 - x % 8)) & 1;
                    dst.copy_from_slice(
                        &self
                            .palette
                            .get(index as usize)
                            .copied()
                            .unwrap_or_default()
                            .to_pixel(),
                    );
                }
            }
            _ => todo!("{}", self.bit_count),
        }
    }
}
