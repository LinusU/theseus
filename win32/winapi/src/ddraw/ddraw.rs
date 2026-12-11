use std::{
    cell::RefCell,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use runtime::*;

use super::types::*;
use crate::{
    POINT, Ptr, RECT,
    ddraw::{GUID, ddraw1, ddraw7, state},
    kernel32,
    user32::{self, HWND},
};

pub struct DirectDraw {
    pub addr: u32,
    pub(super) legacy: Option<u32>,
    pub(super) version2: Option<u32>,
    pub(super) modern: Option<u32>,
    refs: u32,
    pub bytes_per_pixel: u32,
    pub window: Option<Rc<RefCell<user32::Window>>>,
    pub(super) previous_mode: Option<(u32, u32, u32, user32::DisplayMode)>,
}

pub(super) const IID_IDIRECTDRAW: GUID = GUID::new(
    0x6c14db80,
    0xa733,
    0x11ce,
    [0xa5, 0x21, 0, 0x20, 0xaf, 0x0b, 0xe5, 0x60],
);

pub(super) fn query_interface(ctx: &mut Context, this: u32, iid: Ptr<GUID>, out: Ptr<u32>) -> DD {
    let Some(iid) = iid.read(&ctx.memory) else {
        return DD::ERR_INVALIDPARAMS;
    };
    if out.write(&mut ctx.memory, 0).is_none() {
        return DD::ERR_INVALIDPARAMS;
    }
    let mut objects = state().ddraw.borrow_mut();
    let Some(ddraw) = objects.iter_mut().find(|ddraw| ddraw.has_interface(this)) else {
        return DD::ERR_INVALIDPARAMS;
    };
    let interface = match iid {
        super::d3d7::IID_IUNKNOWN => ddraw.addr,
        IID_IDIRECTDRAW => *ddraw.legacy.get_or_insert_with(|| {
            ddraw1::IDirectDraw::new(ctx, &mut kernel32::lock().process_heap)
        }),
        super::ddraw2::IID_IDIRECTDRAW2 => *ddraw.version2.get_or_insert_with(|| {
            super::IDirectDraw2::new(ctx, &mut kernel32::lock().process_heap)
        }),
        ddraw7::IID_IDirectDraw7 => *ddraw.modern.get_or_insert_with(|| {
            ddraw7::IDirectDraw7::new(ctx, &mut kernel32::lock().process_heap)
        }),
        super::d3d7::IID_IDirect3D7 if ddraw.modern == Some(this) => {
            let address = super::IDirect3D7::new(ctx, &mut kernel32::lock().process_heap);
            out.write(&mut ctx.memory, address);
            return DD::OK;
        }
        _ => return DD::E_NOINTERFACE,
    };
    ddraw.refs += 1;
    out.write(&mut ctx.memory, interface);
    DD::OK
}

pub(super) fn add_ref(this: u32) -> u32 {
    let mut objects = state().ddraw.borrow_mut();
    let Some(ddraw) = objects.iter_mut().find(|ddraw| ddraw.has_interface(this)) else {
        return 0;
    };
    ddraw.refs += 1;
    ddraw.refs
}

pub(super) fn release(ctx: &mut Context, this: u32) -> u32 {
    let mut objects = state().ddraw.borrow_mut();
    let Some(index) = objects.iter().position(|ddraw| ddraw.has_interface(this)) else {
        return 0;
    };
    let ddraw = &mut objects[index];
    ddraw.refs -= 1;
    if ddraw.refs > 0 {
        return ddraw.refs;
    }
    let ddraw = objects.swap_remove(index);
    let heap = kernel32::lock();
    for address in [ddraw.legacy, ddraw.version2, ddraw.modern]
        .into_iter()
        .flatten()
    {
        heap.process_heap.free(&mut ctx.memory, address);
    }
    0
}

impl DirectDraw {
    pub(super) fn has_interface(&self, address: u32) -> bool {
        [self.legacy, self.version2, self.modern].contains(&Some(address))
    }

    pub fn set_cooperative_level(&mut self, _hwnd: HWND, _flags: u32) {
        let window = user32::state().window.borrow().as_ref().unwrap().clone();
        self.window = Some(window);
    }
}

struct SurfaceParams {
    is_primary: bool,
    width: u32,
    height: u32,
    format: DDPIXELFORMAT,
    caps: DDSCAPS2,
}

impl DirectDraw {
    pub fn create_surface(
        &mut self,
        desc: &DDSURFACEDESC2,
        new_pointer: &mut dyn FnMut() -> u32,
    ) -> Rc<RefCell<Surface>> {
        let is_primary = desc.dwFlags.contains(DDSD::CAPS)
            && desc.ddsCaps.dwCaps.contains(DDSCAPS::PRIMARYSURFACE);

        let window = self.window.as_ref().unwrap().borrow();
        let width = if desc.dwFlags.contains(DDSD::WIDTH) {
            desc.dwWidth
        } else {
            window.width
        };
        let height = if desc.dwFlags.contains(DDSD::HEIGHT) {
            desc.dwHeight
        } else {
            window.height
        };
        drop(window);

        // An offscreen surface takes the display mode's format unless the app
        // asks for a specific one, which is what lets a palettized game blit
        // between its buffers without conversion.
        let format = if desc.dwFlags.contains(DDSD::PIXELFORMAT)
            && (desc.ddpfPixelFormat.dwRGBBitCount != 0
                || desc.ddpfPixelFormat.dwFlags & super::dxt::FOURCC != 0)
        {
            desc.ddpfPixelFormat.clone()
        } else {
            format_for_bpp(self.bytes_per_pixel)
        };
        let surface = self.create_one_surface(
            new_pointer(),
            &SurfaceParams {
                is_primary,
                width,
                height,
                format: format.clone(),
                caps: desc.ddsCaps.clone(),
            },
        );

        if desc.dwFlags.contains(DDSD::CKSRCBLT) {
            surface.borrow_mut().src_color_key = Some(ColorKey {
                low: desc.ddckCKSrcBlt.dwColorSpaceLowValue,
                high: desc.ddckCKSrcBlt.dwColorSpaceHighValue,
            });
        }
        if desc.dwFlags.contains(DDSD::CKDESTBLT) {
            surface.borrow_mut().dst_color_key = Some(ColorKey {
                low: desc.ddckCKDestBlt.dwColorSpaceLowValue,
                high: desc.ddckCKDestBlt.dwColorSpaceHighValue,
            });
        }

        if let Some(count) = desc.back_buffer_count() {
            assert_eq!(count, 1);
            let mut caps = desc.ddsCaps.clone();
            caps.dwCaps
                .remove(DDSCAPS::PRIMARYSURFACE | DDSCAPS::FRONTBUFFER);
            caps.dwCaps.insert(DDSCAPS::BACKBUFFER | DDSCAPS::FLIP);
            let back = self.create_one_surface(
                new_pointer(),
                &SurfaceParams {
                    is_primary: false,
                    width,
                    height,
                    format,
                    caps,
                },
            );
            back.borrow_mut().primary.replace(surface.clone());
            surface.borrow_mut().attached.replace(back);
        }

        surface
    }

    fn create_one_surface(&mut self, addr: u32, params: &SurfaceParams) -> Rc<RefCell<Surface>> {
        let target = if params.is_primary {
            Target::Window(self.window.as_ref().unwrap().clone())
        } else {
            Target::Offscreen
        };

        let surf = Rc::new(RefCell::new(Surface {
            addr,
            refs: 1,
            width: params.width,
            height: params.height,
            bytes_per_pixel: if params.format.dwFlags & super::dxt::FOURCC != 0 {
                0
            } else {
                params.format.dwRGBBitCount.div_ceil(8)
            },
            format: params.format.clone(),
            caps: params.caps.clone(),
            z_buffer: None,
            generation: next_texture_generation(),
            present_texture: None,
            flipped_generation: None,
            target,
            primary: Default::default(),
            attached: Default::default(),
            pixels: None,
            palette: None,
            clipper: 0,
            texture2: None,
            src_color_key: None,
            dst_color_key: None,
        }));
        // TODO: move surf to ddraw
        state().surf.borrow_mut().insert(addr, surf.clone());
        surf
    }
}

pub enum Target {
    Window(Rc<RefCell<user32::Window>>),
    Offscreen,
}

/// A DDCOLORKEY: the inclusive range of pixel values a blit treats as
/// transparent.
#[derive(Copy, Clone, Debug)]
pub struct ColorKey {
    pub low: u32,
    pub high: u32,
}

impl ColorKey {
    pub fn matches(&self, pixel: u32) -> bool {
        (self.low..=self.high).contains(&pixel)
    }
}

pub struct Surface {
    pub addr: u32,
    /// COM reference count. An app that balances AddRef/Release expects the
    /// surface to outlive the matching Release, so this has to be real.
    pub refs: u32,
    pub width: u32,
    pub height: u32,
    pub bytes_per_pixel: u32,
    pub format: DDPIXELFORMAT,
    pub caps: DDSCAPS2,
    pub z_buffer: Option<u32>,
    pub generation: u64,
    present_texture: Option<host::Surface>,
    flipped_generation: Option<(u64, Option<u64>)>,
    pub target: Target,

    // How does surface attachment actually work?
    // Docs are unclear, and wine's comments are also full of speculation and frustration, ha.
    /// Present on surfaces attached to Target::Window
    pub primary: Option<Rc<RefCell<Surface>>>,
    /// Present on Target::Window, TODO should be vec
    pub attached: Option<Rc<RefCell<Surface>>>,

    /// Address of pixel data.
    pub pixels: Option<u32>,

    pub palette: Option<Rc<RefCell<Palette>>>,
    pub(super) clipper: u32,
    pub(super) texture2: Option<u32>,

    /// Pixel values that read as transparent when this surface is the source
    /// of a blit — how sprites get their transparent background.
    pub src_color_key: Option<ColorKey>,
    /// Pixel values that may be overwritten when this surface is the
    /// destination of a blit.
    pub dst_color_key: Option<ColorKey>,
}

impl Surface {
    pub(super) fn data_size(&self) -> u32 {
        match super::dxt::Dxt::from_format(&self.format) {
            Some(format) => format.size(self.width, self.height),
            None => self.width * self.height * self.bytes_per_pixel,
        }
    }

    pub(super) fn layout(&self) -> (DDSD, u32) {
        if self.format.dwFlags & super::dxt::FOURCC != 0 {
            (DDSD::LINEARSIZE, self.data_size())
        } else {
            (DDSD::PITCH, self.width * self.bytes_per_pixel)
        }
    }

    pub fn lock(&mut self, mem: &mut Memory) -> u32 {
        super::d3d7::sync_surface(mem, self);
        self.lock_pixels(mem)
    }

    pub(super) fn lock_pixels(&mut self, mem: &mut Memory) -> u32 {
        match self.pixels {
            Some(addr) => addr,
            None => {
                let size = self.data_size();
                let addr = kernel32::lock().process_heap.alloc(mem, size);
                // scribble on pixels so we can see it
                mem[addr..][..size as usize].fill(0x8F);
                self.pixels = Some(addr);
                addr
            }
        }
    }

    pub fn unlock(&mut self, mem: &mut Memory) {
        self.mark_changed();
        // Only the primary surface goes straight to the screen. Offscreen
        // pixels stay in guest memory until a draw or flip consumes them.
        if matches!(self.target, Target::Window(_)) {
            self.present(mem);
        }
    }

    pub(super) fn mark_changed(&mut self) {
        self.generation = next_texture_generation();
    }

    pub(super) fn texture_generation(&self) -> u64 {
        self.palette.as_ref().map_or(self.generation, |palette| {
            self.generation.max(palette.borrow().generation)
        })
    }

    /// Convert this surface's pixels to the RGBA the host wants, using
    /// `palette` for palettized formats. Borrows the pixels directly when they
    /// are already RGBA. Returns None when there is nothing to show, e.g. an
    /// 8-bit surface with no palette attached yet.
    pub(super) fn to_rgba<'a>(
        &self,
        mem: &'a Memory,
        palette: &Option<Rc<RefCell<Palette>>>,
    ) -> Option<std::borrow::Cow<'a, [u8]>> {
        let addr = self.pixels?;
        let size = self.data_size();
        let pixels = &mem[addr..][..size as usize];
        if let Some(format) = super::dxt::Dxt::from_format(&self.format) {
            return Some(format.decode(pixels, self.width, self.height).into());
        }
        Some(match self.bytes_per_pixel {
            1 => {
                let palette = palette.as_ref()?;
                let entries = &palette.borrow().entries;
                let mut buf = Vec::with_capacity(pixels.len() * 4);
                for &p in pixels {
                    let entry = &entries[p as usize];
                    // ABGR8888 layout: R,G,B,A in byte order.
                    buf.push(entry.peRed);
                    buf.push(entry.peGreen);
                    buf.push(entry.peBlue);
                    buf.push(255);
                }
                buf.into()
            }
            4 if self.format.dwRBitMask == 0xff && self.format.dwRGBAlphaBitMask == 0xff000000 => {
                pixels.into()
            }
            2 if is_rgb565(&self.format) => {
                let mut rgba = vec![0; pixels.len() * 2];
                for (src, dst) in pixels.chunks_exact(2).zip(rgba.chunks_exact_mut(4)) {
                    dst.copy_from_slice(&unpack_rgb565(u16::from_le_bytes([src[0], src[1]])));
                }
                rgba.into()
            }
            2..=4 if self.format.dwFlags & 0x40 != 0 => {
                let size = self.bytes_per_pixel as usize;
                let channels = PackedColor::new(&self.format);
                let mut rgba = vec![0; pixels.len() / size * 4];
                for (src, dst) in pixels.chunks_exact(size).zip(rgba.chunks_exact_mut(4)) {
                    let mut raw = [0; 4];
                    raw[..size].copy_from_slice(src);
                    dst.copy_from_slice(&channels.unpack(u32::from_le_bytes(raw)));
                }
                rgba.into()
            }
            bpp => {
                log::warn!("unsupported surface format: {bpp} bytes per pixel");
                return None;
            }
        })
    }

    /// Present this surface's own pixel buffer to the window it targets, used
    /// when an app draws directly to the primary surface (via Lock or Blt)
    /// instead of flipping. No-op for non-primary surfaces.
    pub fn present(&mut self, mem: &mut Memory) {
        let Target::Window(window) = &self.target else {
            return;
        };
        let Some(pixels) = self.to_rgba(mem, &self.palette) else {
            return;
        };
        let mut window = window.borrow_mut();
        let texture = self
            .present_texture
            .get_or_insert_with(|| window.host.create_surface(self.width, self.height));
        texture.set_pixels(&pixels, self.width * 4);
        window.host.render(texture);
    }

    pub fn flip(&mut self, mem: &mut Memory) {
        // "Flip can be called only for a surface that has the DDSCAPS_FLIP and DDSCAPS_FRONTBUFFER capabilities."
        let Target::Window(window) = &self.target else {
            unreachable!()
        };

        let mut back = self.attached.as_ref().unwrap().borrow_mut();
        let updated = super::d3d7::sync_surface(mem, &mut back);
        let palette = self.palette.as_ref().or(back.palette.as_ref()).cloned();
        let generation = (
            back.generation,
            palette.as_ref().map(|palette| palette.borrow().generation),
        );
        let mut window = window.borrow_mut();
        if updated || back.flipped_generation != Some(generation) {
            let Some(pixels) = back.to_rgba(mem, &palette) else {
                return;
            };
            let (width, height) = (back.width, back.height);
            let texture = back
                .present_texture
                .get_or_insert_with(|| window.host.create_surface(width, height));
            texture.set_pixels(&pixels, width * 4);
            back.flipped_generation = Some(generation);
        }
        if let Some(texture) = back.present_texture.as_mut() {
            window.host.render(texture);
        }
    }
}

pub struct Palette {
    pub entries: Vec<PALETTEENTRY>,
    pub generation: u64,
}

pub(super) fn next_texture_generation() -> u64 {
    static GENERATION: AtomicU64 = AtomicU64::new(0);
    GENERATION.fetch_add(1, Ordering::Relaxed)
}

pub(super) fn format_for_bpp(bytes_per_pixel: u32) -> DDPIXELFORMAT {
    let mut format = get_pixel_format();
    format.dwRGBBitCount = bytes_per_pixel * 8;
    match bytes_per_pixel {
        1 => {
            format.dwFlags |= 0x20; // DDPF_PALETTEINDEXED8
            format.dwRBitMask = 0;
            format.dwGBitMask = 0;
            format.dwBBitMask = 0;
            format.dwRGBAlphaBitMask = 0;
        }
        2 => {
            format.dwRBitMask = 0xf800;
            format.dwGBitMask = 0x07e0;
            format.dwBBitMask = 0x001f;
            format.dwRGBAlphaBitMask = 0;
        }
        3 => format.dwRGBAlphaBitMask = 0,
        _ => {}
    }
    format
}

pub(super) fn is_rgb565(format: &DDPIXELFORMAT) -> bool {
    format.dwFlags & 0x40 != 0
        && format.dwRGBBitCount == 16
        && format.dwRBitMask == 0xf800
        && format.dwGBitMask == 0x07e0
        && format.dwBBitMask == 0x001f
        && format.dwRGBAlphaBitMask == 0
}

pub(super) fn unpack_rgb565(pixel: u16) -> [u8; 4] {
    // These multiply-shifts round to the same values as scaling by 255/31
    // or 255/63, with intermediates that stay in 16-bit SIMD lanes.
    let expand5 = |value| ((value * 527 + 23) >> 6) as u8;
    let r = expand5(pixel >> 11);
    let g = ((((pixel >> 5) & 63) * 259 + 33) >> 6) as u8;
    let b = expand5(pixel & 31);
    [r, g, b, 255]
}

pub(super) fn pack_rgb565(r: u8, g: u8, b: u8) -> u16 {
    // Round to the nearest 5- or 6-bit channel without widening.
    let narrow5 = |value| (u16::from(value) * 249 + 1014) >> 11;
    let r = narrow5(r);
    let g = (u16::from(g) * 253 + 505) >> 10;
    let b = narrow5(b);
    (r << 11) | (g << 5) | b
}

struct ColorChannel {
    mask: u32,
    shift: u32,
    max: u64,
}

impl ColorChannel {
    fn new(mask: u32) -> Self {
        let shift = mask.trailing_zeros().min(31);
        Self {
            mask,
            shift,
            max: u64::from(mask >> shift),
        }
    }

    fn unpack(&self, raw: u32) -> u8 {
        if self.mask == 0 {
            return 255;
        }
        let value = u64::from((raw & self.mask) >> self.shift);
        ((value * 255 + self.max / 2) / self.max) as u8
    }

    fn pack(&self, value: u8) -> u32 {
        let component = (u64::from(value) * self.max + 127) / 255;
        ((component as u32) << self.shift) & self.mask
    }
}

pub(super) struct PackedColor {
    r: ColorChannel,
    g: ColorChannel,
    b: ColorChannel,
    a: ColorChannel,
}

impl PackedColor {
    pub(super) fn new(format: &DDPIXELFORMAT) -> Self {
        Self {
            r: ColorChannel::new(format.dwRBitMask),
            g: ColorChannel::new(format.dwGBitMask),
            b: ColorChannel::new(format.dwBBitMask),
            a: ColorChannel::new(format.dwRGBAlphaBitMask),
        }
    }

    fn unpack(&self, raw: u32) -> [u8; 4] {
        [
            self.r.unpack(raw),
            self.g.unpack(raw),
            self.b.unpack(raw),
            self.a.unpack(raw),
        ]
    }

    pub(super) fn pack(&self, rgba: [u8; 4]) -> u32 {
        let [r, g, b, a] = rgba;
        self.r.pack(r) | self.g.pack(g) | self.b.pack(b) | self.a.pack(a)
    }
}

/// Report capabilities for the implemented DirectDraw operations. All DDCAPS
/// versions share the leading words; newer layouts additionally have DDSCAPS2.
pub(super) fn write_driver_caps(ctx: &mut Context, driver: Ptr<u32>, emulation: Ptr<u32>) -> DD {
    const DDCAPS_3D: u32 = 0x0000_0001;
    const DDCAPS_BLT: u32 = 0x0000_0040;
    const DDCAPS_BLTCOLORFILL: u32 = 0x0400_0000;
    const DDCAPS2_CANRENDERWINDOWED: u32 = 0x0008_0000;
    const DDSCAPS2_OFFSET: usize = 364;
    const DD_CAPS_MAX_SIZE: usize = DDSCAPS2_OFFSET + 16;
    let (total, free) = video_memory();
    for (out, hardware) in [(driver, true), (emulation, false)] {
        if out.addr == 0 {
            continue;
        }
        let Some(size) = out.read(&ctx.memory).map(|size| size as usize) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if size < 68 || size > DD_CAPS_MAX_SIZE || size % 4 != 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let start = out.addr as usize;
        let Some(buffer) = ctx.memory.bytes.get_mut(start..start.saturating_add(size)) else {
            return DD::ERR_INVALIDPARAMS;
        };
        buffer.fill(0);
        let mut word = |offset: usize, value: u32| {
            if let Some(slot) = buffer.get_mut(offset..offset + 4) {
                slot.copy_from_slice(&value.to_le_bytes());
            }
        };
        let can_draw_3d = hardware && cfg!(not(target_family = "wasm"));
        let mut caps = DDCAPS_BLT | DDCAPS_BLTCOLORFILL;
        let mut surfaces = DDSCAPS::OFFSCREENPLAIN
            | DDSCAPS::PRIMARYSURFACE
            | DDSCAPS::FLIP
            | DDSCAPS::BACKBUFFER
            | DDSCAPS::SYSTEMMEMORY;
        if can_draw_3d {
            caps |= DDCAPS_3D;
            surfaces |=
                DDSCAPS::_3DDEVICE | DDSCAPS::TEXTURE | DDSCAPS::ZBUFFER | DDSCAPS::VIDEOMEMORY;
            word(8, DDCAPS2_CANRENDERWINDOWED);
            word(56, 0x200 | 0x800); // 16-bit and 32-bit depth surfaces
        }
        word(0, size as u32);
        word(4, caps);
        word(60, total);
        word(64, free);
        // SRCCOPY (0xcc) is bit 12 of the seventh ROP capability word.
        word(100 + (0xcc / 32) * 4, 1 << (0xcc % 32));
        word(132, surfaces.bits());
        word(DDSCAPS2_OFFSET, surfaces.bits());
    }
    DD::OK
}

pub(super) fn video_memory() -> (u32, u32) {
    let used: u64 = state()
        .surf
        .borrow()
        .values()
        .map(|surface| u64::from(surface.borrow().data_size()))
        .sum();
    let total = kernel32::lock().process_heap.size;
    (total, u64::from(total).saturating_sub(used) as u32)
}

pub fn get_pixel_format() -> DDPIXELFORMAT {
    DDPIXELFORMAT {
        dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
        dwFlags: 0x00000040,
        dwFourCC: 0,
        dwRGBBitCount: 32,
        dwRBitMask: 0x0000_00FF,
        dwGBitMask: 0x0000_FF00,
        dwBBitMask: 0x00FF_0000,
        dwRGBAlphaBitMask: 0xFF00_0000,
    }
}

#[win32_derive::dllexport]
pub fn DirectDrawCreate(ctx: &mut Context, lpGUID: u32, lplpDD: u32, pUnkOuter: u32) -> DD {
    DirectDrawCreateEx(ctx, lpGUID, lplpDD, 0, pUnkOuter)
}

#[win32_derive::dllexport]
pub fn DirectDrawCreateEx(
    ctx: &mut Context,
    lpGuid: u32,
    lplpDD: u32,
    iid: u32,
    _pUnkOuter: u32,
) -> DD {
    assert!(lpGuid == 0);
    let iid = if iid == 0 {
        None
    } else {
        Some(ctx.memory.read::<GUID>(iid))
    };

    let mut kernel32 = kernel32::lock();
    let addr: u32 = match iid {
        None => ddraw1::IDirectDraw::new(ctx, &mut kernel32.process_heap),
        Some(ddraw7::IID_IDirectDraw7) => {
            ddraw7::IDirectDraw7::new(ctx, &mut kernel32.process_heap)
        }
        _ => panic!(),
    };

    state().ddraw.borrow_mut().push(DirectDraw {
        addr,
        legacy: iid.is_none().then_some(addr),
        version2: None,
        modern: iid.is_some().then_some(addr),
        refs: 1,
        bytes_per_pixel: 4,
        window: None,
        previous_mode: None,
    });

    ctx.memory.write(lplpDD, addr);
    DD::OK
}

#[win32_derive::dllexport]
pub fn DirectDrawEnumerateA(ctx: &mut Context, lpCallback: u32, lpContext: u32) -> DD {
    if lpCallback == 0 {
        return DD::ERR_INVALIDPARAMS;
    }

    let addr = kernel32::lock().process_heap.alloc(
        &mut ctx.memory,
        (DISPLAY_DESCRIPTION.len() + DISPLAY_DRIVER.len()) as u32,
    );
    let driver_addr = addr + DISPLAY_DESCRIPTION.len() as u32;
    ctx.memory[addr..driver_addr].copy_from_slice(DISPLAY_DESCRIPTION);
    ctx.memory[driver_addr..driver_addr + DISPLAY_DRIVER.len() as u32]
        .copy_from_slice(DISPLAY_DRIVER);

    // A null GUID identifies the primary display adapter.
    let callback = ctx.indirect32(lpCallback);
    ctx.call32_x86(callback, vec![0, addr, driver_addr, lpContext]);
    kernel32::lock().process_heap.free(&mut ctx.memory, addr);
    DD::OK
}

pub(super) const DISPLAY_DESCRIPTION: &[u8] = b"Primary Display Driver\0";
pub(super) const DISPLAY_DRIVER: &[u8] = b"display\0";

pub fn read_rect(ctx: &Context, addr: u32) -> Option<RECT> {
    if addr == 0 {
        None
    } else {
        crate::Ptr::<RECT>::new(addr).read(&ctx.memory)
    }
}

/// Copy a rect between two surfaces (which may be the same one; the copy
/// stages through a temporary buffer).
///
/// With a `color_key`, source pixels inside its range are left alone in the
/// destination, which is how sprites get transparent backgrounds.
pub fn blit_copy(
    ctx: &mut Context,
    dst_ptr: u32,
    dst_rect: Option<RECT>,
    src_ptr: u32,
    src_rect: Option<RECT>,
    color_key: Option<ColorKey>,
) -> DD {
    let src_rc = state().surf.borrow_mut().get(&src_ptr).unwrap().clone();
    let dst_rc = state().surf.borrow_mut().get(&dst_ptr).unwrap().clone();
    let (dest_format, dest_bpp, dest_size) = {
        let dst = dst_rc.borrow();
        (
            dst.format.clone(),
            dst.bytes_per_pixel,
            (dst.width, dst.height),
        )
    };
    if let Some(format) = super::dxt::Dxt::from_format(&dest_format) {
        let pixels = {
            let mut src = src_rc.borrow_mut();
            if src_rect.is_some()
                || dst_rect.is_some()
                || color_key.is_some()
                || super::dxt::Dxt::from_format(&src.format) != Some(format)
                || dest_size != (src.width, src.height)
            {
                return DD::ERR_UNSUPPORTED;
            }
            let addr = src.lock(&mut ctx.memory);
            ctx.memory[addr..][..src.data_size() as usize].to_vec()
        };
        let mut dst = dst_rc.borrow_mut();
        let addr = dst.lock(&mut ctx.memory);
        ctx.memory[addr..][..pixels.len()].copy_from_slice(&pixels);
        dst.unlock(&mut ctx.memory);
        return DD::OK;
    }

    let (rows, row_bytes, row_count, bpp) = {
        let mut src = src_rc.borrow_mut();
        let addr = src.lock(&mut ctx.memory);
        let rect = src_rect
            .unwrap_or_else(|| RECT::from_size(src.width, src.height))
            .clip_to_size(src.width, src.height);
        let width = (rect.right - rect.left).max(0) as usize;
        let row_count = (rect.bottom - rect.top).max(0) as usize;
        if super::dxt::Dxt::from_format(&src.format).is_some() {
            if color_key.is_some()
                || !(2..=4).contains(&dest_bpp)
                || dest_format.dwFlags & 0x40 == 0
            {
                return DD::ERR_UNSUPPORTED;
            }
            let rgba = src.to_rgba(&ctx.memory, &None).unwrap();
            let color = PackedColor::new(&dest_format);
            let row_bytes = width * dest_bpp as usize;
            let mut rows = Vec::with_capacity(row_bytes * row_count);
            for y in rect.top..rect.bottom {
                let start = (y as usize * src.width as usize + rect.left as usize) * 4;
                for pixel in rgba[start..][..width * 4].chunks_exact(4) {
                    let packed = color.pack(pixel.try_into().unwrap()).to_le_bytes();
                    rows.extend_from_slice(&packed[..dest_bpp as usize]);
                }
            }
            (rows, row_bytes, row_count, dest_bpp)
        } else {
            let bpp = src.bytes_per_pixel;
            if dest_bpp != bpp || bpp == 0 {
                log::warn!("blit between different pixel formats");
                return DD::OK;
            }
            let stride = src.width * bpp;
            let row_bytes = width * bpp as usize;
            let mut rows = Vec::with_capacity(row_bytes * row_count);
            for y in rect.top..rect.bottom {
                let start = addr + y as u32 * stride + rect.left as u32 * bpp;
                rows.extend_from_slice(&ctx.memory[start..][..row_bytes]);
            }
            (rows, row_bytes, row_count, bpp)
        }
    };

    let mut dst = dst_rc.borrow_mut();
    let addr = dst.lock(&mut ctx.memory);
    let stride = dst.width * bpp;
    let want = dst_rect.unwrap_or_else(|| RECT::from_size(dst.width, dst.height));
    let rect = want.clip_to_size(dst.width, dst.height);
    // Whatever the clip took off the top and left has to come off the
    // source as well, otherwise the image slides instead of being cropped.
    let skip_x = (rect.left - want.left).max(0) as usize * bpp as usize;
    let skip_y = (rect.top - want.top).max(0) as usize;
    // No stretching: copy 1:1, clipped to both rects.
    let copy_bytes = row_bytes
        .saturating_sub(skip_x)
        .min(((rect.right - rect.left).max(0) as u32 * bpp) as usize);
    let copy_rows = row_count
        .saturating_sub(skip_y)
        .min((rect.bottom - rect.top).max(0) as usize);
    for i in 0..copy_rows {
        let dst_start = addr + (rect.top + i as i32) as u32 * stride + rect.left as u32 * bpp;
        let row = &rows[(i + skip_y) * row_bytes + skip_x..][..copy_bytes];
        match color_key {
            None => ctx.memory[dst_start..][..copy_bytes].copy_from_slice(row),
            Some(key) => {
                for (x, pixel) in row.chunks_exact(bpp as usize).enumerate() {
                    let value = match bpp {
                        1 => pixel[0] as u32,
                        2 => u16::from_le_bytes(pixel.try_into().unwrap()) as u32,
                        4 => u32::from_le_bytes(pixel.try_into().unwrap()),
                        _ => {
                            log::warn!("colorkey blit at {bpp} bytes per pixel");
                            return DD::OK;
                        }
                    };
                    if key.matches(value) {
                        continue;
                    }
                    let at = dst_start + x as u32 * bpp;
                    ctx.memory[at..][..bpp as usize].copy_from_slice(pixel);
                }
            }
        }
    }
    dst.unlock(&mut ctx.memory);
    DD::OK
}

pub fn surface_src_color_key(surface: u32) -> Option<ColorKey> {
    let surfaces = state().surf.borrow();
    let key = surfaces.get(&surface)?.borrow().src_color_key;
    if key.is_none() {
        log::warn!("blit asked for a source color key, but none is set");
    }
    key
}

pub fn blt(
    ctx: &mut Context,
    this: u32,
    lpDstRect: u32,
    lpDDSrcSurface: u32,
    lpSrcRect: u32,
    dwFlags: u32,
    lpDDBLTFX: u32,
) -> DD {
    const DDBLT_COLORFILL: u32 = 0x0400;
    const DDBLT_KEYSRC: u32 = 0x8000;
    const DDBLT_KEYSRCOVERRIDE: u32 = 0x0001_0000;
    const DDBLT_WAIT: u32 = 0x0100_0000;
    const KNOWN: u32 = DDBLT_COLORFILL | DDBLT_KEYSRC | DDBLT_KEYSRCOVERRIDE | DDBLT_WAIT;
    if dwFlags & !KNOWN != 0 {
        log::warn!("Blt: ignoring flags {:#x}", dwFlags & !KNOWN);
    }

    let dst_rect = read_rect(ctx, lpDstRect).map(|rect| {
        let surfaces = state().surf.borrow();
        let surface = surfaces[&this].borrow();
        // A primary surface takes screen coordinates, while its SDL texture
        // begins at the client origin of the clipper's associated window.
        if matches!(surface.target, Target::Window(_))
            && let Some(origin) = super::clipper::clipper_window_origin(surface.clipper)
        {
            return rect.add(POINT::default().sub(origin));
        }
        rect
    });
    if dwFlags & DDBLT_COLORFILL != 0 {
        // DDBLTFX.dwFillColor is at offset 80.
        if lpDDBLTFX < 0x1000 || lpDDBLTFX as usize + 84 > ctx.memory.bytes.len() {
            return DD::ERR_INVALIDPARAMS;
        }
        let color = ctx.memory.read::<[u8; 4]>(lpDDBLTFX + 80);
        let dst_rc = state().surf.borrow_mut().get(&this).unwrap().clone();
        let mut dst = dst_rc.borrow_mut();
        let bpp = dst.bytes_per_pixel;
        if !(1..=4).contains(&bpp) {
            return DD::ERR_UNSUPPORTED;
        }
        let rect = dst_rect
            .unwrap_or_else(|| RECT::from_size(dst.width, dst.height))
            .clip_to_size(dst.width, dst.height);
        if rect.left >= rect.right || rect.top >= rect.bottom {
            return DD::OK;
        }
        let addr = dst.lock(&mut ctx.memory);
        let stride = dst.width * bpp;
        let width_bytes = ((rect.right - rect.left) as u32 * bpp) as usize;
        let pixel = &color[..bpp as usize];
        for y in rect.top..rect.bottom {
            let start = addr + y as u32 * stride + rect.left as u32 * bpp;
            for dest in ctx.memory[start..][..width_bytes].chunks_exact_mut(pixel.len()) {
                dest.copy_from_slice(pixel);
            }
        }
        dst.unlock(&mut ctx.memory);
        return DD::OK;
    }

    let color_key = if dwFlags & DDBLT_KEYSRCOVERRIDE != 0 {
        // DDBLTFX.ddckSrcColorkey, past the z-buffer and alpha fields.
        Some(ColorKey {
            low: ctx.memory.read::<u32>(lpDDBLTFX + 92),
            high: ctx.memory.read::<u32>(lpDDBLTFX + 96),
        })
    } else if dwFlags & DDBLT_KEYSRC != 0 {
        surface_src_color_key(lpDDSrcSurface)
    } else {
        None
    };

    let src_rect = read_rect(ctx, lpSrcRect);
    blit_copy(ctx, this, dst_rect, lpDDSrcSurface, src_rect, color_key)
}

pub fn blt_fast(
    ctx: &mut Context,
    this: u32,
    dwX: u32,
    dwY: u32,
    lpDDSrcSurface: u32,
    lpSrcRect: u32,
    dwTrans: u32,
) -> DD {
    const DDBLTFAST_SRCCOLORKEY: u32 = 0x0001;
    const DDBLTFAST_DESTCOLORKEY: u32 = 0x0002;
    const DDBLTFAST_WAIT: u32 = 0x0010;
    const KNOWN: u32 = DDBLTFAST_SRCCOLORKEY | DDBLTFAST_DESTCOLORKEY | DDBLTFAST_WAIT;
    if dwTrans & !KNOWN != 0 {
        log::warn!("BltFast: ignoring flags {:#x}", dwTrans & !KNOWN);
    }
    if dwTrans & DDBLTFAST_DESTCOLORKEY != 0 {
        // Would need to test the destination pixel rather than the source;
        // no caller has needed it.
        log::warn!("BltFast: destination color key not supported");
    }
    let color_key = if dwTrans & DDBLTFAST_SRCCOLORKEY != 0 {
        surface_src_color_key(lpDDSrcSurface)
    } else {
        None
    };

    let src_rect = read_rect(ctx, lpSrcRect);
    let (w, h) = match &src_rect {
        Some(r) => ((r.right - r.left).max(0), (r.bottom - r.top).max(0)),
        None => {
            let src = state()
                .surf
                .borrow_mut()
                .get(&lpDDSrcSurface)
                .unwrap()
                .clone();
            let src = src.borrow();
            (src.width as i32, src.height as i32)
        }
    };
    let dst_rect = RECT {
        left: dwX as i32,
        top: dwY as i32,
        right: dwX as i32 + w,
        bottom: dwY as i32 + h,
    };
    blit_copy(
        ctx,
        this,
        Some(dst_rect),
        lpDDSrcSurface,
        src_rect,
        color_key,
    )
}

pub fn set_color_key(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
    let key = if lpDDColorKey == 0 {
        None
    } else {
        // DDCOLORKEY: dwColorSpaceLowValue, dwColorSpaceHighValue.
        Some(ColorKey {
            low: ctx.memory.read::<u32>(lpDDColorKey),
            high: ctx.memory.read::<u32>(lpDDColorKey + 4),
        })
    };
    let surfaces = state().surf.borrow();
    let Some(surface) = surfaces.get(&this) else {
        return DD::ERR_GENERIC;
    };
    let mut surface = surface.borrow_mut();
    if dwFlags & (DDCKEY_SRCOVERLAY | DDCKEY_DESTOVERLAY) != 0 {
        log::warn!("SetColorKey: overlays are not supported");
    }
    if dwFlags & DDCKEY_DESTBLT != 0 {
        surface.dst_color_key = key;
    } else {
        surface.src_color_key = key;
        surface.mark_changed();
    }
    DD::OK
}

pub fn get_color_key(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
    let key = {
        let surfaces = state().surf.borrow();
        let Some(surface) = surfaces.get(&this) else {
            return DD::ERR_GENERIC;
        };
        let surface = surface.borrow();
        if dwFlags & DDCKEY_DESTBLT != 0 {
            surface.dst_color_key
        } else {
            surface.src_color_key
        }
    };
    let Some(key) = key else {
        return DD::ERR_NOCOLORKEY;
    };
    ctx.memory.write::<u32>(lpDDColorKey, key.low);
    ctx.memory.write::<u32>(lpDDColorKey + 4, key.high);
    DD::OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb565_fast_path_preserves_pixel_values() {
        let format = format_for_bpp(2);
        assert!(is_rgb565(&format));
        let masks = PackedColor::new(&format);
        for raw in 0..=u16::MAX {
            let rgba = unpack_rgb565(raw);
            assert_eq!(rgba, masks.unpack(u32::from(raw)));
            assert_eq!(pack_rgb565(rgba[0], rgba[1], rgba[2]), raw);
        }
        for value in 0..=u8::MAX {
            let rgba = [value, value, value, 255];
            assert_eq!(
                u32::from(pack_rgb565(value, value, value)),
                masks.pack(rgba)
            );
        }
    }
}
