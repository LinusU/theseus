use std::{cell::RefCell, rc::Rc};

use runtime::*;
use zerocopy::FromBytes;

use super::types::*;
use crate::{
    RECT,
    ddraw::{GUID, ddraw1, ddraw7, state},
    kernel32,
    user32::{self, HWND},
};

pub struct DirectDraw {
    /// The interface pointer the object was created with — its identity.
    pub addr: u32,
    /// Additional interface pointers a cross-version `QueryInterface` handed
    /// out for this same object (e.g. an `IDirectDraw7` vtable on an
    /// `IDirectDraw` object). They share the object's lifetime.
    pub aliases: Vec<u32>,
    /// COM reference count. An app that releases a DirectDraw object and
    /// creates a new one expects the old one's window binding to die with it.
    pub refs: u32,
    pub bytes_per_pixel: u32,
    pub window: Option<Rc<RefCell<user32::Window>>>,
}

impl DirectDraw {
    pub fn set_cooperative_level(&mut self, hwnd: HWND, _flags: u32) {
        // A null hwnd resets the device to normal mode and unbinds it from
        // the cooperative-level window. A non-null hwnd binds the current
        // window — the model has only one — which may not exist yet in a
        // headless session or before the app's window is created.
        self.window = if hwnd.is_null() {
            None
        } else {
            user32::state().window.borrow().as_ref().cloned()
        };
    }
}

/// Whether `addr..addr + bytes` is a range a guest may supply: outside the
/// null page and fully inside emulated memory.
pub(crate) fn guest_range(ctx: &Context, addr: u32, bytes: u32) -> bool {
    addr >= 0x1000
        && (addr as usize)
            .checked_add(bytes as usize)
            .is_some_and(|end| end <= ctx.memory.bytes.len())
}

struct SurfaceParams {
    is_primary: bool,
    width: u32,
    height: u32,
    bytes_per_pixel: u32,
    caps: DDSCAPS2,
    pixel_format: DDPIXELFORMAT,
}

impl DirectDraw {
    /// Surfaces target the cooperative-level window, so this returns `None`
    /// when no window was bound yet rather than fabricating a display.
    pub fn create_surface(
        &mut self,
        desc: &DDSURFACEDESC2,
        new_pointer: &mut dyn FnMut() -> Option<u32>,
    ) -> Option<Rc<RefCell<Surface>>> {
        let is_primary = desc.dwFlags.contains(DDSD::CAPS)
            && desc.ddsCaps.dwCaps.contains(DDSCAPS::PRIMARYSURFACE);

        let window = self.window.as_ref()?.borrow();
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
        let bytes_per_pixel = if desc.dwFlags.contains(DDSD::PIXELFORMAT) {
            let bits = desc.ddpfPixelFormat.dwRGBBitCount;
            if bits == 0 {
                self.bytes_per_pixel
            } else {
                bits.div_ceil(8)
            }
        } else {
            self.bytes_per_pixel
        };

        // Surface pixels come out of the 64 MiB process heap on first Lock,
        // and a non-32bpp DC needs a width*height*4 scratch buffer, so
        // reject dimensions that can never be backed rather than panicking
        // on an out-of-memory or overflowing allocation later.
        const MAX_SURFACE_BYTES: u64 = 64 << 20;
        const MAX_SURFACE_DIMENSION: u32 = 8192;
        if width > MAX_SURFACE_DIMENSION || height > MAX_SURFACE_DIMENSION {
            log::warn!("ddraw: rejecting {width}x{height} surface outside host texture limits");
            return None;
        }
        let pixels = width as u64 * height as u64;
        let worst = pixels * u64::from(bytes_per_pixel.max(4));
        if worst > MAX_SURFACE_BYTES {
            log::warn!(
                "ddraw: rejecting {width}x{height}x{bytes_per_pixel} surface needing {worst} bytes"
            );
            return None;
        }

        let caps = if desc.dwFlags.contains(DDSD::CAPS) {
            desc.ddsCaps
        } else if is_primary {
            DDSCAPS2 {
                dwCaps: DDSCAPS::PRIMARYSURFACE,
                ..Default::default()
            }
        } else {
            DDSCAPS2::default()
        };

        // Keep the requested pixel format so the rasterizer can decode
        // alpha-bearing textures (1555/4444) instead of assuming 565, and
        // so a depth surface keeps its declared z/stencil bit masks.
        let pixel_format = if desc.dwFlags.contains(DDSD::PIXELFORMAT)
            && desc.ddpfPixelFormat.dwFlags & (0x40 | 0x400) != 0
        // DDPF_RGB | DDPF_ZBUFFER
        {
            desc.ddpfPixelFormat.clone()
        } else {
            // Unspecified formats take a format matching the surface's
            // actual byte depth.
            surface_pixel_format(bytes_per_pixel)
        };

        let surface = self.create_one_surface(
            new_pointer()?,
            &SurfaceParams {
                is_primary,
                width,
                height,
                bytes_per_pixel,
                caps,
                pixel_format: pixel_format.clone(),
            },
        )?;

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
            // Only a single back buffer is modeled; anything more fails
            // creation rather than faking a longer flip chain.
            if count != 1 {
                return None;
            }
            // The implicit back buffer shares the primary's caps minus
            // PRIMARYSURFACE, plus the BACKBUFFER role.
            let mut back_caps = caps;
            back_caps.dwCaps &= !DDSCAPS::PRIMARYSURFACE;
            back_caps.dwCaps |= DDSCAPS::BACKBUFFER;
            let back = self.create_one_surface(
                new_pointer()?,
                &SurfaceParams {
                    is_primary: false,
                    width,
                    height,
                    bytes_per_pixel,
                    caps: back_caps,
                    pixel_format: pixel_format.clone(),
                },
            )?;
            back.borrow_mut().primary.replace(surface.clone());
            let mut surface_mut = surface.borrow_mut();
            surface_mut.attached.replace(back.clone());
            surface_mut.attachments.push(back);
        }

        // A complex mipmap texture carries the rest of its chain as attached
        // surfaces, each level half the previous one's size, so the game can
        // walk GetAttachedSurface and fill each level.
        if desc.dwFlags.contains(DDSD::MIPMAPCOUNT) && caps.dwCaps.contains(DDSCAPS::MIPMAP) {
            // dwMipMapCount counts the base level too.
            let levels = desc.dwMipMapCount_dwRefreshRate_dwSrcVBHandle.max(1);
            let mut parent = surface.clone();
            let (mut w, mut h) = (width, height);
            for _ in 1..levels {
                w = (w / 2).max(1);
                h = (h / 2).max(1);
                let level = self.create_one_surface(
                    new_pointer()?,
                    &SurfaceParams {
                        is_primary: false,
                        width: w,
                        height: h,
                        bytes_per_pixel,
                        caps,
                        pixel_format: pixel_format.clone(),
                    },
                )?;
                parent.borrow_mut().attachments.push(level.clone());
                parent = level;
                if w == 1 && h == 1 {
                    break;
                }
            }
        }

        Some(surface)
    }

    fn create_one_surface(
        &mut self,
        addr: u32,
        params: &SurfaceParams,
    ) -> Option<Rc<RefCell<Surface>>> {
        let window = self.window.as_ref()?;
        let target = if params.is_primary {
            Target::Window(window.clone())
        } else {
            let texture = window
                .borrow_mut()
                .host
                .create_surface(params.width, params.height);
            Target::Texture(texture)
        };

        let surf = Rc::new(RefCell::new(Surface {
            addr,
            refs: 1,
            width: params.width,
            height: params.height,
            bytes_per_pixel: params.bytes_per_pixel,
            target,
            caps: params.caps,
            pixel_format: params.pixel_format.clone(),
            primary: Default::default(),
            attached: Default::default(),
            attachments: Vec::new(),
            pixels: None,
            palette: None,
            clipper: None,
            src_color_key: None,
            dst_color_key: None,
            private_data: Default::default(),
            uniqueness: 1,
            priority: 0,
            max_lod: 0,
            rgba_scratch: Vec::new(),
            present_scratch: Vec::new(),
        }));
        // TODO: move surf to ddraw
        state().surf.borrow_mut().insert(addr, surf.clone());
        crate::ddraw::d3d7::bump_rast_epoch();
        Some(surf)
    }
}

pub enum Target {
    Window(Rc<RefCell<user32::Window>>),
    Texture(host::Surface),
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

/// Expand 8bpp indexed pixels to ABGR8888 through `entries`. A palette can
/// legally have fewer than 256 entries (DDPCAPS_4BIT etc.); out-of-range
/// indices fall back to black rather than panicking the host.
fn expand_palettized(pixels: &[u8], entries: &[PALETTEENTRY], buf: &mut Vec<u8>) {
    for &p in pixels {
        let entry = entries.get(p as usize);
        // ABGR8888 layout: R,G,B,A in byte order.
        buf.push(entry.map_or(0, |e| e.peRed));
        buf.push(entry.map_or(0, |e| e.peGreen));
        buf.push(entry.map_or(0, |e| e.peBlue));
        buf.push(0);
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
    pub target: Target,

    // How does surface attachment actually work?
    // Docs are unclear, and wine's comments are also full of speculation and frustration, ha.
    /// Present on surfaces attached to Target::Window
    pub primary: Option<Rc<RefCell<Surface>>>,
    /// Present on Target::Window, TODO should be vec
    pub attached: Option<Rc<RefCell<Surface>>>,
    /// Every surface attached through AddAttachedSurface or an implicit
    /// flipping chain. `attached` stays the front/back flip link while this
    /// tracks the whole set so DeleteAttachedSurface and
    /// EnumAttachedSurfaces can see z-buffers and friends.
    pub attachments: Vec<Rc<RefCell<Surface>>>,

    /// Address of pixel data.
    pub pixels: Option<u32>,

    pub palette: Option<Rc<RefCell<Palette>>>,

    /// The DDSCAPS2 the surface was created with, reported by GetCaps.
    pub caps: DDSCAPS2,

    /// The requested pixel format — the rasterizer needs the channel masks
    /// to decode 1555/4444 textures instead of assuming 565.
    pub pixel_format: DDPIXELFORMAT,

    /// The IDirectDrawClipper interface pointer attached through SetClipper.
    /// Clipper objects are not modeled (they only affect windowed-mode blits),
    /// so the pointer is tracked but never dereferenced.
    pub clipper: Option<u32>,

    /// Pixel values that read as transparent when this surface is the source
    /// of a blit — how sprites get their transparent background.
    pub src_color_key: Option<ColorKey>,
    /// Pixel values that may be overwritten when this surface is the
    /// destination of a blit.
    pub dst_color_key: Option<ColorKey>,

    /// Application data attached through SetPrivateData, keyed by tag GUID.
    pub private_data: std::collections::HashMap<GUID, Vec<u8>>,
    /// Bumped by ChangeUniquenessValue so a caller can tell whether the
    /// surface contents were touched between two queries.
    pub uniqueness: u32,
    /// Texture-management values: retained and reported, but the emulated
    /// device has no eviction policy or mip chain to act on them.
    pub priority: u32,
    pub max_lod: u32,

    /// Reusable RGBA conversion buffer for `to_rgba` — a fresh multi-MB
    /// allocation every frame would pay mmap/page-fault costs per call.
    pub rgba_scratch: Vec<u8>,
    /// Reusable raw-frame copy for the deferred present: the stage
    /// buffer is memcpy'd under a brief lock so the conversion and
    /// host upload don't hold it against `render_copy` claimants.
    pub present_scratch: Vec<u8>,
}

/// Global flip counter — `Surface::present` reads it to suppress staged
/// deferred frames older than a direct present.
static FLIP_N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Per-flip debug env knobs, read once — `env::var` allocates and scans
/// environ, so calling it every flip measurably slows the present path.
struct FlipKnobs {
    ped_probe: bool,
    ride: Option<String>,
    rpl_probe: bool,
    rpl_play: Option<u64>,
    rpl_event: bool,
    flip_dump: Option<String>,
    flip_dump_at: u64,
    stage_dump: Option<String>,
    stage_dump_at: u64,
}
static FLIP_KNOBS: std::sync::LazyLock<FlipKnobs> = std::sync::LazyLock::new(|| {
    let v = |n: &str| std::env::var(n).ok();
    FlipKnobs {
        ped_probe: v("THESEUS_PED_PROBE").is_some(),
        ride: v("THESEUS_RIDE"),
        rpl_probe: v("THESEUS_RPL_PROBE").is_some(),
        rpl_play: v("THESEUS_RPL_PLAY").and_then(|s| s.parse::<u64>().ok()),
        rpl_event: v("THESEUS_RPL_EVENT").is_some(),
        flip_dump: v("THESEUS_FLIP_DUMP"),
        flip_dump_at: v("THESEUS_FLIP_DUMP_AT")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        stage_dump: v("THESEUS_STAGE_DUMP"),
        stage_dump_at: v("THESEUS_STAGE_DUMP_AT")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
    }
});

impl Surface {
    /// The guest address of the surface's pixels, allocating them from the
    /// process heap on first use. `None` when the heap cannot satisfy the
    /// request; surface dimensions are bounded at creation, so this only
    /// fails when the heap is exhausted.
    pub fn lock(&mut self, mem: &mut Memory) -> Option<u32> {
        match self.pixels {
            Some(addr) => Some(addr),
            None => {
                let size = self.width * self.height * self.bytes_per_pixel;
                let Some(addr) = kernel32::lock().process_heap.try_alloc(mem, size) else {
                    log::error!(
                        "surface {}x{}x{} pixels do not fit the process heap",
                        self.width,
                        self.height,
                        self.bytes_per_pixel
                    );
                    return None;
                };
                // scribble on pixels so we can see it
                if let Some(buf) = mem
                    .bytes
                    .get_mut(addr as usize..addr as usize + size as usize)
                {
                    buf.fill(0x8F);
                }
                self.pixels = Some(addr);
                // The d3d7 draw-snapshot cache reads `pixels` (mip chains
                // end at the first unfilled level), so a first allocation
                // must invalidate it.
                crate::ddraw::d3d7::bump_rast_epoch();
                Some(addr)
            }
        }
    }

    pub fn unlock(&mut self, mem: &mut Memory) {
        match self.target {
            // Writes to the primary surface go straight to the screen.
            Target::Window(_) => self.present(mem),
            // A texture-target surface's host copy is only ever shown
            // through the flip/present of the window chain it backs, and
            // that path re-uploads the texture itself — converting the
            // pixels here would be work no observer can see.
            Target::Texture(_) => {}
        }
    }

    /// Convert this surface's pixels to the RGBA the host wants, using
    /// `palette` for palettized formats. Borrows the pixels directly when they
    /// are already RGBA. Returns None when there is nothing to show, e.g. an
    /// 8-bit surface with no palette attached yet.
    /// Convert this surface's pixels to RGBA. Narrow formats fill `out`
    /// (callers pass the surface's `rgba_scratch` so per-frame conversions
    /// reuse one allocation); 32bpp surfaces borrow guest memory directly.
    pub(crate) fn to_rgba<'a>(
        &self,
        mem: &'a Memory,
        palette: &Option<Rc<RefCell<Palette>>>,
        out: &'a mut Vec<u8>,
    ) -> Option<&'a [u8]> {
        let addr = self.pixels?;
        let size = self.width * self.height * self.bytes_per_pixel;
        let Some(pixels) = mem
            .bytes
            .get(addr as usize..)
            .and_then(|b| b.get(..size as usize))
        else {
            log::warn!(
                "surface {}x{}x{} pixels at {addr:#x} out of range",
                self.width,
                self.height,
                self.bytes_per_pixel
            );
            return None;
        };
        self.pixels_to_rgba(pixels, palette, out)
    }

    /// Convert a raw pixel buffer — guest-memory or a deferred-present
    /// staging copy — to the RGBA the host wants, using `palette` for
    /// palettized formats.
    pub(crate) fn pixels_to_rgba<'a>(
        &self,
        pixels: &'a [u8],
        palette: &Option<Rc<RefCell<Palette>>>,
        out: &'a mut Vec<u8>,
    ) -> Option<&'a [u8]> {
        Some(match self.bytes_per_pixel {
            1 => {
                let palette = palette.as_ref()?;
                let entries = &palette.borrow().entries;
                out.clear();
                out.reserve_exact(pixels.len() * 4);
                expand_palettized(pixels, entries, out);
                &out[..]
            }
            2 => {
                // Decode through the surface's declared channel masks so
                // alpha-bearing 1555/4444 textures survive the RGBA round
                // trip; a plain 565 surface lands on the same values.
                let pf = &self.pixel_format;
                let masked = pf.dwFlags & 0x40 != 0;
                out.clear();
                out.resize(pixels.len() * 2, 0);
                // The masked path scales each channel by a divide; for
                // masks of <=8 bits a per-channel LUT turns that into a
                // table lookup (built once per call, ~130 divides total
                // instead of ~4 per pixel).
                let masks = [
                    pf.dwRBitMask,
                    pf.dwGBitMask,
                    pf.dwBBitMask,
                    pf.dwRGBAlphaBitMask,
                ];
                let lut_ok = masked && masks.iter().all(|m| m.count_ones() <= 8);
                let (luts, shifts): ([[u8; 256]; 4], [u32; 4]) = if lut_ok {
                    let mut luts = [[0u8; 256]; 4];
                    let mut shifts = [0u32; 4];
                    for (c, (&m, &def)) in masks.iter().zip([0u8, 0, 0, 255].iter()).enumerate() {
                        // mask 0 reports 32 zeros — clamp so the shift
                        // stays in range (the masked value is 0 either
                        // way, landing on the channel's default entry).
                        shifts[c] = m.trailing_zeros().min(31);
                        if m == 0 {
                            luts[c][0] = def;
                            continue;
                        }
                        let max = (1u64 << m.count_ones()) - 1;
                        for v in 0..=max {
                            luts[c][v as usize] = ((v * 255 + max / 2) / max) as u8;
                        }
                    }
                    (luts, shifts)
                } else {
                    ([[0u8; 256]; 4], [0; 4])
                };
                // The common RGB565/no-alpha framebuffer takes a NEON
                // path (~8 px/iter); LUT covers other masked layouts.
                #[cfg(target_arch = "aarch64")]
                let is565 = masked
                    && pf.dwRBitMask == 0xF800
                    && pf.dwGBitMask == 0x07E0
                    && pf.dwBBitMask == 0x001F
                    && pf.dwRGBAlphaBitMask == 0;
                let conv = |src: &[u8], dst: &mut [u8]| {
                    #[cfg(target_arch = "aarch64")]
                    if is565 {
                        unsafe { super::d3d7::neon::conv_565(src, dst) };
                        return;
                    }
                    if lut_ok {
                        for (pixel, o) in src.chunks_exact(2).zip(dst.chunks_exact_mut(4)) {
                            let v = u16::from_le_bytes([pixel[0], pixel[1]]) as u32;
                            o[0] = luts[0][((v & masks[0]) >> shifts[0]) as usize];
                            o[1] = luts[1][((v & masks[1]) >> shifts[1]) as usize];
                            o[2] = luts[2][((v & masks[2]) >> shifts[2]) as usize];
                            o[3] = luts[3][((v & masks[3]) >> shifts[3]) as usize];
                        }
                    } else if masked {
                        for (pixel, o) in src.chunks_exact(2).zip(dst.chunks_exact_mut(4)) {
                            let v = u16::from_le_bytes([pixel[0], pixel[1]]) as u32;
                            o[0] = mask_to_u8(v, pf.dwRBitMask, 0);
                            o[1] = mask_to_u8(v, pf.dwGBitMask, 0);
                            o[2] = mask_to_u8(v, pf.dwBBitMask, 0);
                            o[3] = mask_to_u8(v, pf.dwRGBAlphaBitMask, 255);
                        }
                    } else {
                        for (pixel, o) in src.chunks_exact(2).zip(dst.chunks_exact_mut(4)) {
                            let v = u16::from_le_bytes([pixel[0], pixel[1]]) as u32;
                            let (r, g, b) = (v >> 11, (v >> 5) & 0x3f, v & 0x1f);
                            // Replicate the high bits into the low ones so
                            // full-scale values stay full-scale.
                            o[0] = (r << 3 | r >> 2) as u8;
                            o[1] = (g << 2 | g >> 4) as u8;
                            o[2] = (b << 3 | b >> 2) as u8;
                            o[3] = 0;
                        }
                    }
                };
                // The conv is ~2ns/px NEON; the pool's wake+join latency
                // (~ms) only pays off when the serial pass would take far
                // longer, so only genuinely huge surfaces band.
                let k = if pixels.len() >= 4 * 1024 * 1024 {
                    crate::ddraw::d3d7::ENV_KNOBS
                        .par_threads
                        .clamp(1, crate::ddraw::d3d7::MAX_BANDS)
                } else {
                    1
                };
                let h = self.height as usize;
                let (srow, drow) = (self.width as usize * 2, self.width as usize * 4);
                if k <= 1 || h < k {
                    conv(pixels, &mut out[..]);
                } else {
                    let rows_per = h.div_ceil(k);
                    struct ConvCtx<'x> {
                        src: *const u8,
                        dst: *mut u8,
                        h: usize,
                        rows_per: usize,
                        srow: usize,
                        drow: usize,
                        conv: &'x (dyn Fn(&[u8], &mut [u8]) + Send + Sync),
                    }
                    unsafe fn conv_band(ctx: usize, band: usize) {
                        let c = unsafe { &*(ctx as *const ConvCtx) };
                        let row0 = band * c.rows_per;
                        if row0 < c.h {
                            let rows = c.rows_per.min(c.h - row0);
                            // SAFETY: bands touch disjoint row ranges.
                            let sc = unsafe {
                                std::slice::from_raw_parts(c.src.add(row0 * c.srow), rows * c.srow)
                            };
                            let dc = unsafe {
                                std::slice::from_raw_parts_mut(
                                    c.dst.add(row0 * c.drow),
                                    rows * c.drow,
                                )
                            };
                            (c.conv)(sc, dc);
                        }
                    }
                    let cc = ConvCtx {
                        src: pixels.as_ptr(),
                        dst: out[..].as_mut_ptr(),
                        h,
                        rows_per,
                        srow,
                        drow,
                        conv: &conv,
                    };
                    crate::ddraw::d3d7::run_bands(conv_band, &cc as *const ConvCtx as usize);
                }
                &out[..]
            }
            4 => pixels,
            bpp => {
                log::warn!("unsupported surface format: {bpp} bytes per pixel");
                return None;
            }
        })
    }

    /// Convert the RGBA scratch buffer a DC draws in back to this surface's
    /// own format, honoring the declared channel masks so alpha-bearing
    /// 1555/4444 textures keep their layout. Other depths warn and leave the
    /// surface unchanged.
    pub fn write_rgba(&mut self, mem: &mut Memory, rgba: &[u8], dst: u32) {
        match self.bytes_per_pixel {
            2 => {
                let pf = &self.pixel_format;
                let masked = pf.dwFlags & 0x40 != 0;
                for (i, px) in rgba.chunks_exact(4).enumerate() {
                    let v = if masked {
                        u8_to_mask(px[0], pf.dwRBitMask)
                            | u8_to_mask(px[1], pf.dwGBitMask)
                            | u8_to_mask(px[2], pf.dwBBitMask)
                            | u8_to_mask(px[3], pf.dwRGBAlphaBitMask)
                    } else {
                        ((px[0] as u32 >> 3) << 11)
                            | ((px[1] as u32 >> 2) << 5)
                            | (px[2] as u32 >> 3)
                    };
                    mem.write::<u16>(dst + i as u32 * 2, v as u16);
                }
            }
            bpp => {
                log::warn!("ReleaseDC: no RGBA->{}bpp conversion", bpp * 8);
            }
        }
    }

    // App can write pixels to back buffer but attach palette to front buffer,
    // so take palette as an argument.
    fn update_texture(&mut self, mem: &mut Memory, palette: &Option<Rc<RefCell<Palette>>>) {
        let mut scratch = std::mem::take(&mut self.rgba_scratch);
        let pixels = self.to_rgba(mem, palette, &mut scratch);
        let width = self.width;
        if let Some(pixels) = pixels {
            match &mut self.target {
                // A window-target surface has no texture of its own; present()
                // borrows the back buffer's. AddAttachedSurface can make such a
                // surface another surface's flip link, so this is a soft no-op
                // rather than a panic — flip() reports ERR_INVALIDSURFACETYPE.
                Target::Window(_) => {
                    log::debug!("update_texture on a window-target surface; nothing to upload")
                }
                Target::Texture(texture) => {
                    texture.set_pixels(pixels, width * 4);
                }
            }
        }
        self.rgba_scratch = scratch;
    }

    /// Present this surface's own pixel buffer to the window it targets, used
    /// when an app draws directly to the primary surface (via Lock or Blt)
    /// instead of flipping. No-op for non-primary surfaces.
    pub fn present(&mut self, mem: &mut Memory) {
        let Target::Window(window) = &self.target else {
            return;
        };
        // We have no texture of our own; borrow the back buffer's.
        let Some(back) = self.attached.clone() else {
            return;
        };
        let mut scratch = std::mem::take(&mut self.rgba_scratch);
        let pixels = self.to_rgba(mem, &self.palette, &mut scratch);
        let Some(pixels) = pixels else {
            self.rgba_scratch = scratch;
            return;
        };
        let mut back = back.borrow_mut();
        let Target::Texture(texture) = &mut back.target else {
            self.rgba_scratch = scratch;
            return;
        };
        texture.set_pixels(pixels, self.width * 4);
        window.borrow_mut().host.render(texture);
        // The live front surface is newer than any staged back-buffer
        // copy — suppress those so they can't regress the screen.
        crate::ddraw::d3d7::defer_mark(FLIP_N.load(std::sync::atomic::Ordering::Relaxed));
        self.rgba_scratch = scratch;
    }

    pub fn flip(&mut self, mem: &mut Memory) -> DD {
        // "Flip can be called only for a surface that has the DDSCAPS_FLIP and DDSCAPS_FRONTBUFFER capabilities."
        let Target::Window(window) = &self.target else {
            return DD::ERR_INVALIDSURFACETYPE;
        };

        let Some(back) = self.attached.as_ref() else {
            return DD::ERR_INVALIDSURFACETYPE;
        };
        let mut back = back.borrow_mut();
        // Refresh the back buffer's texture every flip, not just in
        // palettized modes — a palette is only needed to expand indexed
        // pixels, while 16/32bpp buffers convert without one.
        let flip_n = FLIP_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // THESEUS_PED_PROBE dumps the MM2 pedestrian manager's guest state
        // (spawned array, per-ped world positions, camera world position) so
        // the ped render-path investigation can compare live ped positions
        // against the camera frustum. The manager is the game's
        // `aiPedestrianManager` singleton.
        if FLIP_KNOBS.ped_probe && flip_n.is_multiple_of(120) {
            let mgr = 0x6b1df0u32;
            let base = mem.read::<u32>(mgr + 0x80);
            let cnt = mem.read::<u16>(mgr + 0x84) as i16 as i32;
            let mut active = 0u32;
            let mut head = mem.read::<u32>(mgr + 0x88);
            while head != 0 && active < 300 {
                head = mem.read::<u32>(head + 0x98);
                active += 1;
            }
            let f = |p: u32, o: u32| mem.read::<f32>(p + o);
            let (mut minx, mut maxx, mut minz, mut maxz) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
            for i in 0..cnt as u32 {
                let p = base.wrapping_add(i * 0x134);
                let (x, z) = (f(p, 0x60), f(p, 0x68));
                (minx, maxx) = (minx.min(x), maxx.max(x));
                (minz, maxz) = (minz.min(z), maxz.max(z));
            }
            log::warn!(
                "PED[{flip_n}] base={base:#x} cnt={cnt} active={active} \
                 pos60 x[{minx:.0}..{maxx:.0}] z[{minz:.0}..{maxz:.0}]"
            );
            // camera world position from the current VIEW transform
            for dev in super::d3d7::d3d_state().devices.borrow().values() {
                if let Some(v) = dev.transforms.get(&2u32) {
                    // camera pos = -(R^T * t) for row-major view [R | t]
                    let (r, t) = (
                        [[v[0], v[4], v[8]], [v[1], v[5], v[9]], [v[2], v[6], v[10]]],
                        [v[12], v[13], v[14]],
                    );
                    let cp = [
                        -(r[0][0] * t[0] + r[0][1] * t[1] + r[0][2] * t[2]),
                        -(r[1][0] * t[0] + r[1][1] * t[1] + r[1][2] * t[2]),
                        -(r[2][0] * t[0] + r[2][1] * t[1] + r[2][2] * t[2]),
                    ];
                    log::warn!(
                        "  cam=({:.0},{:.0},{:.0}) fwd=({:.2},{:.2},{:.2})",
                        cp[0],
                        cp[1],
                        cp[2],
                        v[2],
                        v[6],
                        v[10]
                    );
                }
            }
        }
        // THESEUS_RIDE drags the player through a race so a scripted run can
        // reach the post-race results screen, which requires a real player
        // finish. Each flip it replays the leading opponent's recorded
        // trajectory into the player's body position, so the player visits
        // every checkpoint the leader passed through, in order. With
        // THESEUS_RIDE=win the player is instead planted a few metres ahead
        // of the leader's travel direction, so it reaches every checkpoint
        // and the finish line first. THESEUS_RIDE=dnf holds the player ~120 m
        // short of the live route end, so the leader crosses the finish while
        // the player is still mid-race and the run ends in GAME OVER. The car
        // list head is the global at 0x6B1F60 (node+0x14 = car, node+0x2C =
        // next; the head node's car is the player). A car's body is at
        // car+0xB8 and its position vec3 at body+0x90; the checkpoint
        // proximity test accepts any car within 75 m.
        if let Some(mode) = &FLIP_KNOBS.ride {
            ride_leader(mem, flip_n, mode);
        }
        // THESEUS_RPL_PROBE dumps the MM2 replay manager's guest state (the
        // `mmReplayManager` singleton at 0x626228): its mode flags (+0x18
        // playing, +0x19 init-request, +0x1A start-request, +0x1B stream
        // one-shot, +0x1C..+0x1E widget toggles, +0x28 stream mode), the
        // playback cursor at +0x20, the sample-count field +0x40, the child
        // list at +0x08, and the global tagged stream at 0x6A2CFC/0x6A2D00.
        // Recording or playback would show up as a moving cursor/count or an
        // open stream; all-zero means the manager sits dormant.
        if FLIP_KNOBS.rpl_probe && flip_n.is_multiple_of(120) {
            let mgr = mem.read::<u32>(0x626228);
            if mgr == 0 {
                log::warn!("RPL[{flip_n}] mgr=null");
            } else {
                let b = |o: u32| mem.read::<u8>(mgr + o);
                log::warn!(
                    "RPL[{flip_n}] mgr={mgr:#x} f18={} f19={} f1a={} f1b={} f1c={} f1d={} f1e={} \
                     f28={} cur={:#x} cnt={} strm={:#x}/{} kids={:#x}",
                    b(0x18),
                    b(0x19),
                    b(0x1a),
                    b(0x1b),
                    b(0x1c),
                    b(0x1d),
                    b(0x1e),
                    b(0x28),
                    mem.read::<u32>(mgr + 0x20),
                    mem.read::<u16>(mgr + 0x40),
                    mem.read::<u32>(0x6a2cfc),
                    mem.read::<u8>(0x6a2d00),
                    mem.read::<u32>(mgr + 0x8),
                );
                // Player car position (same layout as ride_leader's walk:
                // head node 0x6B1F60 -> +0x14 car -> +0xB8 body -> +0x90 pos).
                let head = mem.read::<u32>(0x6b1f60);
                if head != 0 {
                    let car = mem.read::<u32>(head + 0x14);
                    let body = if car != 0 {
                        mem.read::<u32>(car + 0xb8)
                    } else {
                        0
                    };
                    if body != 0 {
                        let x = mem.read::<f32>(body + 0x90);
                        let y = mem.read::<f32>(body + 0x94);
                        let z = mem.read::<f32>(body + 0x98);
                        log::warn!("RPL[{flip_n}] car={car:#x} pos=({x:.0},{y:.0},{z:.0})");
                    }
                }
                // Opponent car positions from the aiMap array (base
                // [0x6B1DF0+0x68], count u16 at +0x6C, stride 0x9794) — a
                // race where every opponent's position freezes while the
                // timer runs means a mid-course AI stall.
                use std::sync::{LazyLock, Mutex};
                static CAR_FIELD: LazyLock<Mutex<Option<u32>>> = LazyLock::new(Mutex::default);
                let opp_base = mem.read::<u32>(0x6b1df0 + 0x68);
                let opp_cnt = mem.read::<u16>(0x6b1df0 + 0x6c) as u32;
                if opp_base != 0 && opp_cnt > 0 {
                    let opps: Vec<u32> = (0..opp_cnt.min(16))
                        .map(|i| opp_base.wrapping_add(i * 0x9794))
                        .filter(|&o| plausible_ptr(o))
                        .collect();
                    let mut cf = CAR_FIELD.lock().unwrap_or_else(|e| e.into_inner());
                    if cf.is_none() {
                        let mut best_score = 0usize;
                        for f in (0x10..0x9794).step_by(4) {
                            let n = opps
                                .iter()
                                .map(|&o| mem.read::<u32>(o.wrapping_add(f)))
                                .filter(|&c| car_pos(mem, c).is_some())
                                .count();
                            if n > best_score {
                                best_score = n;
                                *cf = Some(f);
                            }
                        }
                    }
                    if let Some(f) = *cf {
                        let poss: Vec<String> = opps
                            .iter()
                            .filter_map(|&o| {
                                car_pos(mem, mem.read::<u32>(o.wrapping_add(f)))
                                    .map(|p| format!("({:.0},{:.0},{:.0})", p[0], p[1], p[2]))
                            })
                            .collect();
                        log::warn!("RPL[{flip_n}] opps[{}] {poss:?}", poss.len());
                    }
                }
            }
        }
        // THESEUS_RPL_PLAY=<flip> pokes the manager's start-playback request
        // byte (+0x1A) once, as if the unreachable results-screen REPLAY
        // action had fired: the next Update enters +0x18 playback, reopens
        // the debug stream for reading, and replays the recorded input ring
        // through the registered child. If the car then drives itself with
        // no input, replay playback works end to end.
        if let Some(at) = FLIP_KNOBS.rpl_play
            && flip_n == at
        {
            let mgr = mem.read::<u32>(0x626228);
            if mgr != 0 {
                mem.write::<u8>(mgr + 0x1a, 1);
                log::warn!("RPL-PLAY[{flip_n}] +0x1A=1 poked on {mgr:#x}");
            }
        }
        // THESEUS_RPL_EVENT tries to fire the results screen's REPLAY action
        // (event 0x10), the dead code no shipped button emits. It dumps the
        // interface manager's screen-object fields (the results screen sits at
        // mgr+0xC, vtable 0x5AFB44; its event source at mgr+0xFC) and, once the
        // screen is found, writes 0x10 to the event source's pending-event slot
        // [src+0x74] every flip. Note the write alone does not trigger the
        // save: the results screen's action handler is input-driven, so a real
        // button press posts through the widget system and overwrites the slot
        // before the dispatch reads it — confirmed dead code, not a fix.
        if FLIP_KNOBS.rpl_event {
            use std::sync::atomic::{AtomicU32, Ordering};
            static RPL_SRC: AtomicU32 = AtomicU32::new(0);
            let mut src = RPL_SRC.load(Ordering::Relaxed);
            let mgr = mem.read::<u32>(0x6af10c);
            if flip_n.is_multiple_of(240) && plausible_ptr(mgr) {
                // Dump the manager's pointer fields that reference vtable'd
                // objects — one is the active results screen.
                let mut flds = String::new();
                for o in (0..0x140u32).step_by(4) {
                    let p = mem.read::<u32>(mgr + o);
                    if plausible_ptr(p)
                        && let Some(vt) = mem.try_read::<u32>(p)
                        && (0x5a0000..0x5c0000).contains(&vt)
                    {
                        flds.push_str(&format!(" +{o:x}={p:#x}(vt={vt:#x})"));
                    }
                }
                log::warn!("RPL-EVT[{flip_n}] mgr={mgr:#x} screens:{flds}");
            }
            if src == 0 && flip_n.is_multiple_of(240) {
                let mut a = 0x580_0000u32;
                while a < 0x700_0000 {
                    if let Some(0x5afb44) = mem.try_read::<u32>(a)
                        && plausible_ptr(mem.read::<u32>(a + 0x1c))
                    {
                        src = mem.read::<u32>(a + 0x1c);
                        RPL_SRC.store(src, Ordering::Relaxed);
                        log::warn!("RPL-EVT found results screen {a:#x} src={src:#x}");
                        break;
                    }
                    a += 4;
                }
            }
            if plausible_ptr(src) && mem.read::<u32>(src + 0x74) != 0x10 {
                mem.write::<u32>(src + 0x74, 0x10);
                if flip_n.is_multiple_of(240) {
                    log::warn!("RPL-EVT[{flip_n}] pending REPLAY on src={src:#x}");
                }
            }
        }
        log::debug!(
            "flip[{flip_n}]: front={:#x} back={:#x} back.pixels={:#x} {}x{}",
            self.addr,
            back.addr,
            back.pixels.unwrap_or(0),
            back.width,
            back.height,
        );
        // Deferred present: push a class-strided copy of the finished
        // back buffer into a staging slot, then upload whichever stage
        // completed — the raster queue keeps draining behind the guest
        // instead of this thread waiting on it. A `defer_take` miss
        // presents nothing at all: the screen keeps the last staged
        // frame and the pipeline caps (QUEUE_CAP/PENDING_CAP) bound how
        // far ahead the guest can run. Draining on a miss would mark
        // the just-enqueued copies stale and force every later flip to
        // drain too, so the synchronous path below runs only when
        // deferral never engaged this flip.
        let bpp = back.bytes_per_pixel;
        let dump_path = FLIP_KNOBS.flip_dump.as_deref();
        let dump_now = dump_path.is_some() && flip_n == FLIP_KNOBS.flip_dump_at;
        let mut deferred = false;
        if !dump_now && let Some(addr) = back.pixels.filter(|_| matches!(bpp, 1 | 2 | 4)) {
            let (w, h) = (back.width, back.height);
            let row_bytes = w * bpp;
            deferred =
                crate::ddraw::d3d7::defer_flip_copy(mem, addr, row_bytes, row_bytes, h, flip_n);
            if deferred && let Some((stage, _)) = crate::ddraw::d3d7::defer_take(row_bytes, h) {
                // Snapshot the stage under a short lock: converting and
                // uploading while it is held stalls every `render_copy`
                // claimant on a recycled slot for the whole present.
                let mut staged = std::mem::take(&mut back.present_scratch);
                {
                    let buf = stage.buf.lock().unwrap_or_else(|e| e.into_inner());
                    let raw: &[u8] = unsafe {
                        &*(buf.as_slice() as *const [std::sync::atomic::AtomicU8] as *const [u8])
                    };
                    staged.clear();
                    staged.extend_from_slice(raw);
                }
                let src = &staged[..];
                // THESEUS_STAGE_DUMP=<path> writes the staged 16bpp frame
                // as a PPM once (THESEUS_STAGE_DUMP_AT, default flip 0)
                // — what the deferred path actually presents.
                if let Some(path) = FLIP_KNOBS.stage_dump.as_deref()
                    && flip_n == FLIP_KNOBS.stage_dump_at
                    && bpp == 2
                {
                    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
                    for px in src.chunks_exact(2) {
                        let p = u16::from_le_bytes([px[0], px[1]]);
                        out.push((((p >> 11) & 0x1f) << 3) as u8);
                        out.push((((p >> 5) & 0x3f) << 2) as u8);
                        out.push(((p & 0x1f) << 3) as u8);
                    }
                    let _ = std::fs::write(path, out);
                }
                let mut scratch = std::mem::take(&mut back.rgba_scratch);
                if let Some(pixels) = back.pixels_to_rgba(src, &self.palette, &mut scratch)
                    && let Target::Texture(texture) = &mut back.target
                {
                    texture.set_pixels(pixels, w * 4);
                    window.borrow_mut().host.render(texture);
                }
                back.rgba_scratch = scratch;
                back.present_scratch = staged;
            }
        }
        if !deferred {
            // The frame's queued draws must land before the upload —
            // deferral is off or unavailable (a busy stage ring skips
            // its enqueue instead of forcing this drain).
            crate::ddraw::d3d7::flush_raster_at(mem, "flip");
            crate::ddraw::d3d7::defer_mark(flip_n);
            back.update_texture(mem, &self.palette);
            // THESEUS_FLIP_DUMP=<path> writes the back buffer's raw guest
            // pixels as a PPM once (on the Nth flip, N from
            // THESEUS_FLIP_DUMP_AT), so we can compare against what the
            // texture shows.
            if let Some(path) = dump_path
                && dump_now
                && let (Some(addr), true) = (back.pixels, back.bytes_per_pixel == 2)
            {
                let (w, h) = (back.width, back.height);
                let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
                for i in 0..(w * h) {
                    let p = mem.read::<u16>(addr + i * 2);
                    out.push((((p >> 11) & 0x1f) << 3) as u8);
                    out.push((((p >> 5) & 0x3f) << 2) as u8);
                    out.push(((p & 0x1f) << 3) as u8);
                }
                let _ = std::fs::write(path, out);
            }
            let Target::Texture(texture) = &mut back.target else {
                return DD::ERR_INVALIDSURFACETYPE;
            };
            let mut window = window.borrow_mut();
            window.host.render(texture);
        }
        DD::OK
    }
}

/// Backing state for `THESEUS_RIDE` (see `flip`). Positions are sampled once
/// per flip; `paths`/`route` record where cars have been.
#[derive(Default)]
struct RideState {
    /// The discovered opponent-object field that points at its car.
    car_field: Option<u32>,
    /// The common race start point (first observed pack position).
    start: Option<[f32; 3]>,
    /// Full per-car path history, used to splice a new leader's path in.
    paths: std::collections::HashMap<u32, Vec<[f32; 3]>>,
    /// Last flip each car's path grew; a car not seen moving recently is
    /// stalled and should not be picked as the route leader.
    moved_at: std::collections::HashMap<u32, u64>,
    /// Merged leading-edge route the player walks through.
    route: Vec<[f32; 3]>,
    /// Player's index into `route`; advances one point per flip.
    pi: usize,
    /// The car whose path currently extends `route`.
    leader: Option<u32>,
}

/// Whether `v` could be a live guest pointer into emulated memory (not the
/// null page, not a small constant, 4-aligned).
fn plausible_ptr(v: u32) -> bool {
    (0x1_0000..0x8000_0000).contains(&v) && v.is_multiple_of(4)
}

/// `car` looks like a vehicle object: car+0xB8 is a body pointer and
/// body+0x90 holds a finite world-space position.
fn car_pos(mem: &Memory, car: u32) -> Option<[f32; 3]> {
    if !plausible_ptr(car) {
        return None;
    }
    // try_read: the scan reads arbitrary object fields as would-be pointers,
    // so values that merely look aligned (a float like 1.0f -> 0x3F800000)
    // must not spam the out-of-bounds error log.
    let body = mem.try_read::<u32>(car.wrapping_add(0xb8))?;
    if !plausible_ptr(body) {
        return None;
    }
    let pos = [
        mem.try_read::<f32>(body + 0x90)?,
        mem.try_read::<f32>(body + 0x94)?,
        mem.try_read::<f32>(body + 0x98)?,
    ];
    // Finite, in world range, and not the degenerate origin — a zeroed body
    // would otherwise pass the shape test.
    let ok = pos.iter().all(|c| c.is_finite() && c.abs() < 100_000.0)
        && pos.iter().any(|c| c.abs() > 1.0);
    ok.then_some(pos)
}

/// Copies a racing opponent's trailing position into the player car. The
/// write lands on the physics body's position at body+0x90; that is the same
/// field the checkpoint proximity trigger and the renderer read.
///
/// The player is the head node of the car list at 0x6B1F60 (node+0x14 = car,
/// node+0x2C = next) — the same pointer aiMap's player slot 0 at
/// 0x6B1DF0+0xB0+0x14 holds. Opponents are the aiMap's contiguous array at
/// [0x6B1DF0+0x68] (count u16 at +0x6C, stride 0x9794); each opponent object
/// references its car at a field discovered once by scanning for a pointer to
/// a car-shaped object (car+0xB8 = body, body+0x90 = world position).
fn ride_leader(mem: &mut Memory, flip_n: u64, mode: &str) {
    let win = mode == "win";
    let dnf = mode == "dnf";
    use std::sync::{LazyLock, Mutex};
    static STATE: LazyLock<Mutex<RideState>> = LazyLock::new(Mutex::default);
    let head = mem.read::<u32>(0x6b1f60);
    if head == 0 {
        return;
    }
    let player_car = mem.read::<u32>(head + 0x14);
    let Some(player_pos) = car_pos(mem, player_car) else {
        return;
    };
    let player_body = mem.read::<u32>(player_car + 0xb8);
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let dump = flip_n.is_multiple_of(240);

    let opp_base = mem.read::<u32>(0x6b1df0 + 0x68);
    let opp_cnt = mem.read::<u16>(0x6b1df0 + 0x6c) as u32;
    let opps: Vec<u32> = (0..opp_cnt.min(16))
        .map(|i| opp_base.wrapping_add(i * 0x9794))
        .filter(|&o| plausible_ptr(o))
        .collect();
    // Discover the opponent->car field once: pick the field that yields a
    // distinct live car position on the most opponents.
    if state.car_field.is_none() && !opps.is_empty() {
        let mut best_f = None;
        let mut best_score = 0usize;
        for f in (0x10..0x9794).step_by(4) {
            let cars: std::collections::HashSet<u32> = opps
                .iter()
                .map(|&o| mem.read::<u32>(o.wrapping_add(f)))
                .filter(|&c| car_pos(mem, c).is_some())
                .collect();
            if cars.len() > best_score && cars.len() >= 2 {
                best_score = cars.len();
                best_f = Some(f);
            }
        }
        state.car_field = best_f;
        if dump {
            log::warn!(
                "RIDE[{flip_n}] scan opps={} car_field={best_f:?} score={best_score}",
                opps.len()
            );
        }
    }
    // Sample every opponent's position and pick the leader. A parked or
    // crashed car can sit far from the start without racing, so displacement
    // alone follows a stalled car off-course; prefer the car that has
    // traveled the longest path AND is still moving (its path grew within the
    // last ~240 flips), which keeps the route advancing toward the finish.
    let mut best: Option<(u32, usize)> = None;
    for &opp in &opps {
        let Some(field) = state.car_field else { break };
        let car = mem.read::<u32>(opp.wrapping_add(field));
        let Some(pos) = car_pos(mem, car) else {
            continue;
        };
        if car == player_car {
            continue;
        }
        let grew = {
            let path = state.paths.entry(car).or_default();
            let grew = path.last().is_none_or(|l| dist2(*l, pos) > 4.0);
            if grew {
                path.push(pos);
            }
            (grew, path.len())
        };
        if state.start.is_none() {
            state.start = Some(pos);
        }
        if grew.0 {
            state.moved_at.insert(car, flip_n);
        }
        let moving = state
            .moved_at
            .get(&car)
            .is_some_and(|&t| flip_n.saturating_sub(t) < 240);
        // A car that parked after covering a long path is a race finisher —
        // its recorded path is complete and reaches the finish, so it must
        // stay a valid leader even though it is no longer moving. Without
        // this, once the winner parks the ride switches to a still-moving
        // backmarker that may never finish.
        let finished = grew.1 > 200;
        if (moving || finished) && grew.1 > 12 && best.is_none_or(|(_, s)| grew.1 > s) {
            best = Some((car, grew.1));
        }
    }
    // Win mode: plant the player a few metres ahead of the leader along its
    // direction of travel, so the player touches every checkpoint just before
    // the leader does and crosses the finish first.
    if win && let Some((leader, _)) = best {
        let lpath = &state.paths[&leader];
        let cur = *lpath.last().unwrap();
        let dir = if lpath.len() >= 2 {
            let prev = lpath[lpath.len() - 2];
            let d = [cur[0] - prev[0], cur[1] - prev[1], cur[2] - prev[2]];
            let n = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if n > 0.5 {
                [d[0] / n, d[1] / n, d[2] / n]
            } else {
                [0.0, 0.0, 0.0]
            }
        } else {
            [0.0, 0.0, 0.0]
        };
        let pos = [
            cur[0] + dir[0] * 5.0,
            cur[1] + dir[1] * 5.0,
            cur[2] + dir[2] * 5.0,
        ];
        mem.write::<f32>(player_body + 0x90, pos[0]);
        mem.write::<f32>(player_body + 0x94, pos[1]);
        mem.write::<f32>(player_body + 0x98, pos[2]);
        if dump {
            log::warn!(
                "RIDE-WIN[{flip_n}] player_car={player_car:#x} leader={leader:#x} \
                 pos=({:.0},{:.0},{:.0})",
                pos[0],
                pos[1],
                pos[2]
            );
        }
        return;
    }
    // Extend the route with the leader's trajectory. On a leadership change
    // splice the new leader's recorded path in at the point nearest the
    // current route end, so the player still passes through every checkpoint
    // stretch the new leader already covered.
    if let Some((leader, _)) = best {
        let lpath = &state.paths[&leader];
        match state.leader {
            None => {
                state.route = lpath.clone();
                state.leader = Some(leader);
            }
            Some(l) if l == leader => {
                if let (Some(&p), Some(&last)) = (lpath.last(), state.route.last())
                    && dist2(last, p) > 4.0
                {
                    state.route.push(p);
                }
            }
            _ => {
                // Anchor the splice at the player's current position, not the
                // route end: the new leader's path continues from wherever it
                // passed nearest the player, so the merged route still covers
                // the checkpoints ahead of the player in order.
                let j = lpath
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| {
                        dist2(**a, player_pos)
                            .partial_cmp(&dist2(**b, player_pos))
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                let tail: Vec<[f32; 3]> = lpath[j..].to_vec();
                let pi = state.pi;
                state.route.truncate(pi);
                if dump {
                    log::warn!(
                        "RIDE[{flip_n}] splice leader={leader:#x} \
                         route_len={} + {}",
                        state.route.len(),
                        tail.len()
                    );
                }
                state.route.extend(tail);
                state.leader = Some(leader);
            }
        }
    }
    // If the player has been moved far off the route (race restarted, back
    // at the grid), the recorded route is stale — drop it and start over.
    if let Some(&pos) = state.route.get(state.pi).or(state.route.last())
        && dist2(pos, player_pos) > 250_000.0
    {
        log::warn!(
            "RIDE[{flip_n}] reset route (player {:.0}m off path)",
            dist2(pos, player_pos).sqrt()
        );
        state.route.clear();
        state.paths.clear();
        state.moved_at.clear();
        state.start = None;
        state.leader = None;
        state.pi = 0;
        return;
    }
    // Walk the player forward along the route one point per flip; unlike a
    // fixed trail-behind, this keeps the player moving through checkpoints
    // even after the leader parks at the finish. In dnf mode the walk index
    // is clamped ~60 samples (≈120 m at one sample per 2 m travelled) short
    // of the live route end: while the leader moves the route keeps growing
    // so the player keeps racing, but once the leader parks at the finish the
    // player stalls outside the 75 m checkpoint radius and the leader's
    // finish ends the player's race in GAME OVER.
    let cap = if dnf {
        state.route.len().saturating_sub(60)
    } else {
        usize::MAX
    };
    let Some(&pos) = state.route.get(state.pi.min(cap)) else {
        // The leader has parked (route exhausted). Its final position sits
        // just short of or exactly on the finish trigger — keep stepping the
        // player a couple of metres per flip along the leader's final
        // direction so the player rolls through the finish line instead of
        // stalling on the last recorded sample.
        if !dnf && state.route.len() >= 2 && state.pi - state.route.len() < 40 {
            let a = state.route[state.route.len() - 2];
            let b = *state.route.last().unwrap();
            let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let len = d[0].hypot(d[1]).hypot(d[2]).max(0.001);
            let step = 2.0 * (state.pi - state.route.len() + 1) as f32;
            let pos = [
                b[0] + d[0] / len * step,
                b[1] + d[1] / len * step,
                b[2] + d[2] / len * step,
            ];
            state.pi += 1;
            mem.write::<f32>(player_body + 0x90, pos[0]);
            mem.write::<f32>(player_body + 0x94, pos[1]);
            mem.write::<f32>(player_body + 0x98, pos[2]);
            if dump {
                log::warn!(
                    "RIDE[{flip_n}] overrun pos=({:.0},{:.0},{:.0})",
                    pos[0],
                    pos[1],
                    pos[2]
                );
            }
        } else if dump {
            log::warn!(
                "RIDE[{flip_n}] no-route opps={} opp_cnt={opp_cnt} \
                 pi={} route={} player_car={player_car:#x} \
                 player_pos=({:.1},{:.1},{:.1})",
                opps.len(),
                state.pi,
                state.route.len(),
                player_pos[0],
                player_pos[1],
                player_pos[2]
            );
        }
        return;
    };
    state.pi += 1;
    mem.write::<f32>(player_body + 0x90, pos[0]);
    mem.write::<f32>(player_body + 0x94, pos[1]);
    mem.write::<f32>(player_body + 0x98, pos[2]);
    if dump {
        log::warn!(
            "RIDE[{flip_n}] player_car={player_car:#x} pi={} route={} \
             pos=({:.0},{:.0},{:.0})",
            state.pi,
            state.route.len(),
            pos[0],
            pos[1],
            pos[2]
        );
    }
}

fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

pub struct Palette {
    pub entries: Vec<PALETTEENTRY>,
    /// COM reference count. Surfaces hold a reference for the time a palette
    /// is attached, so an app releasing its own pointer must not kill it.
    pub refs: u32,
}

/// Shared body for `IDirectDraw::CreatePalette`/`IDirectDraw7::CreatePalette`:
/// reads the caller's initial PALETTEENTRY table (or zero-initializes when
/// absent), registers a palette object, and returns its interface pointer.
/// `new_pointer` allocates the interface object with the right vtable.
pub fn create_palette(
    ctx: &mut Context,
    flags: u32,
    lp_entries: u32,
    lplp_pal: u32,
    new_pointer: impl FnOnce(&mut Context) -> Option<u32>,
) -> DD {
    if !guest_range(ctx, lplp_pal, 4) {
        return DD::ERR_INVALIDPARAMS;
    }
    // DDPCAPS_8BIT/4BIT/2BIT/1BIT choose the table size; absent a depth flag
    // the default is 256.
    let count = if flags & DDPCAPS::_8BIT.bits() != 0 {
        256
    } else if flags & DDPCAPS::_4BIT.bits() != 0 {
        16
    } else if flags & DDPCAPS::_2BIT.bits() != 0 {
        4
    } else if flags & DDPCAPS::_1BIT.bits() != 0 {
        2
    } else {
        256
    };
    let entries = if lp_entries == 0 {
        vec![
            PALETTEENTRY {
                peRed: 0,
                peGreen: 0,
                peBlue: 0,
                peFlags: 0,
            };
            count
        ]
    } else {
        let Some(bytes) = ctx.memory.bytes.get(lp_entries as usize..) else {
            return DD::ERR_INVALIDPARAMS;
        };
        match <[PALETTEENTRY]>::ref_from_prefix_with_elems(bytes, count) {
            Ok((entries, _)) => entries.to_vec(),
            Err(_) => return DD::ERR_INVALIDPARAMS,
        }
    };
    let Some(ptr) = new_pointer(ctx) else {
        return DD::ERR_OUTOFMEMORY;
    };
    state()
        .palette
        .borrow_mut()
        .insert(ptr, Rc::new(RefCell::new(Palette { entries, refs: 1 })));
    ctx.memory.write::<u32>(lplp_pal, ptr);
    DD::OK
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

/// The `DDPIXELFORMAT` matching a surface's byte depth, used when the
/// guest did not declare a format. The 32-bit masks match
/// `get_pixel_format` — surface memory is RGBA byte order, so R sits in
/// the low byte.
pub(crate) fn surface_pixel_format(bpp: u32) -> DDPIXELFORMAT {
    let (flags, count, r, g, b, a) = match bpp {
        1 => (0x40 | 0x20, 8, 0, 0, 0, 0), // DDPF_RGB | DDPF_PALETTEINDEXED8
        2 => (0x40, 16, 0xF800, 0x07E0, 0x001F, 0),
        _ => (0x40, 32, 0x0000_00FF, 0x0000_FF00, 0x00FF_0000, 0xFF00_0000),
    };
    DDPIXELFORMAT {
        dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
        dwFlags: flags,
        dwFourCC: 0,
        dwRGBBitCount: count,
        dwRBitMask: r,
        dwGBitMask: g,
        dwBBitMask: b,
        dwRGBAlphaBitMask: a,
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
    unsafe { super::init_vtables(ctx) };
    if let Some(guid) = crate::Ptr::<GUID>::new(lpGuid).read(&ctx.memory) {
        log::debug!("DirectDrawCreateEx with GUID {guid:?}");
    }
    let iid = if iid == 0 {
        None
    } else {
        let Some(iid) = crate::Ptr::<GUID>::new(iid).read(&ctx.memory) else {
            return DD::ERR_INVALIDPARAMS;
        };
        Some(iid)
    };
    if !guest_range(ctx, lplpDD, 4) {
        return DD::ERR_INVALIDPARAMS;
    }

    let mut kernel32 = kernel32::lock();
    let addr = match iid {
        None => ddraw1::IDirectDraw::new(ctx, &mut kernel32.process_heap),
        Some(ddraw7::IID_IDirectDraw7) => {
            ddraw7::IDirectDraw7::new(ctx, &mut kernel32.process_heap)
        }
        // The emulated object exposes only IDirectDraw and IDirectDraw7.
        Some(_) => return DD::E_NOINTERFACE,
    };
    let Some(addr) = addr else {
        return DD::ERR_OUTOFMEMORY;
    };

    let mut ddraw = state().ddraw.borrow_mut();
    *ddraw = Some(DirectDraw {
        addr,
        aliases: Vec::new(),
        refs: 1,
        bytes_per_pixel: 4,
        window: None,
    });

    ctx.memory.write(lplpDD, addr);
    DD::OK
}

pub(crate) fn alloc_string(ctx: &mut Context, s: &str) -> Option<u32> {
    let kernel32 = kernel32::lock();
    let addr = kernel32
        .process_heap
        .try_alloc(&mut ctx.memory, s.len() as u32)?;
    drop(kernel32);
    if let Some(dst) = ctx
        .memory
        .bytes
        .get_mut(addr as usize..addr as usize + s.len())
    {
        dst.copy_from_slice(s.as_bytes());
    }
    Some(addr)
}

#[win32_derive::dllexport]
pub fn DirectDrawEnumerateA(ctx: &mut Context, lpCallback: u32, lpContext: u32) -> DD {
    // A null-page callback would dispatch to a missing block and halt.
    if lpCallback < 0x1000 {
        return DD::ERR_GENERIC;
    }
    let Some(desc) = alloc_string(ctx, "Primary Display Driver\0") else {
        return DD::ERR_OUTOFMEMORY;
    };
    let Some(name) = alloc_string(ctx, "DISPLAY\0") else {
        kernel32::lock().process_heap.free(&mut ctx.memory, desc);
        return DD::ERR_OUTOFMEMORY;
    };
    let callback = ctx.indirect(lpCallback);
    // LPDDENUMCALLBACK is (GUID*, desc, name, context); the primary display
    // driver's GUID is NULL.
    ctx.call32_x86(callback, vec![0, desc, name, lpContext]);
    DD::OK
}

#[win32_derive::dllexport]
pub fn DirectDrawEnumerateExA(
    ctx: &mut Context,
    lpCallback: u32,
    lpContext: u32,
    _dwFlags: u32,
) -> DD {
    // A null-page callback would dispatch to a missing block and halt.
    if lpCallback < 0x1000 {
        return DD::ERR_GENERIC;
    }
    let Some(guid_addr) = alloc_zeroed_guid(ctx) else {
        return DD::ERR_OUTOFMEMORY;
    };
    let Some(desc) = alloc_string(ctx, "Primary Display Driver\0") else {
        kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, guid_addr);
        return DD::ERR_OUTOFMEMORY;
    };
    let Some(name) = alloc_string(ctx, "DISPLAY\0") else {
        let kernel32 = kernel32::lock();
        kernel32.process_heap.free(&mut ctx.memory, guid_addr);
        kernel32.process_heap.free(&mut ctx.memory, desc);
        return DD::ERR_OUTOFMEMORY;
    };
    let callback = ctx.indirect(lpCallback);
    ctx.call32_x86(callback, vec![guid_addr, desc, name, lpContext, 0]);
    DD::OK
}

pub fn read_rect(ctx: &Context, addr: u32) -> Option<RECT> {
    if addr == 0 {
        None
    } else {
        crate::Ptr::<RECT>::new(addr).read(&ctx.memory)
    }
}

/// The `lpSurface` value for a Lock restricted to the rect at `rect_addr`:
/// DirectDraw hands back the address of the region's first pixel while the
/// reported pitch still spans whole surface rows. `None` when a non-null
/// rect pointer is unreadable.
pub(crate) fn lock_offset(
    ctx: &Context,
    rect_addr: u32,
    width: u32,
    height: u32,
    bytes_per_pixel: u32,
    pixels: u32,
) -> Option<u32> {
    if rect_addr == 0 {
        return Some(pixels);
    }
    let rect = read_rect(ctx, rect_addr)?.clip_to_size(width, height);
    // A rect entirely outside the surface clips to an empty region whose
    // origin can sit past the edge; clamp so the returned address stays
    // inside the allocation.
    let top = (rect.top.max(0) as u32).min(height);
    let left = (rect.left.max(0) as u32).min(width);
    let pitch = width * bytes_per_pixel;
    Some(pixels + top * pitch + left * bytes_per_pixel)
}

/// Shared body for a cross-version surface `QueryInterface`: allocate an
/// interface pointer with `new_pointer` for the surface behind `this` and
/// register it as another map entry naming the same object.
pub(crate) fn surface_alias(
    ctx: &mut Context,
    this: u32,
    ppv: u32,
    new_pointer: fn(&mut Context, &mut crate::heap::Heap) -> Option<u32>,
) -> DD {
    let surface = {
        let surfaces = state().surf.borrow();
        match surfaces.get(&this) {
            Some(surface) => surface.clone(),
            None => return DD::ERR_INVALIDPARAMS,
        }
    };
    let mut kernel32 = kernel32::lock();
    let Some(addr) = new_pointer(ctx, &mut kernel32.process_heap) else {
        return DD::ERR_OUTOFMEMORY;
    };
    drop(kernel32);
    surface.borrow_mut().refs += 1;
    state().surf.borrow_mut().insert(addr, surface);
    crate::ddraw::d3d7::bump_rast_epoch();
    ctx.memory.write::<u32>(ppv, addr);
    DD::OK
}

/// Shared body for surface `Release`: decrements the object's ref count and,
/// at zero, frees the pixel buffer and drops every interface-pointer map
/// entry naming the dead object.
pub(crate) fn release_surface(ctx: &mut Context, this: u32) -> u32 {
    let surface = {
        let surfaces = state().surf.borrow();
        match surfaces.get(&this) {
            Some(surface) => surface.clone(),
            None => return 0,
        }
    };
    let remaining = {
        let mut surface = surface.borrow_mut();
        surface.refs = surface.refs.saturating_sub(1);
        surface.refs
    };
    if remaining > 0 {
        return remaining;
    }
    // Games recreate surfaces when changing screens, so returning the
    // pixels keeps the heap from growing without bound.
    let (pixels, palette) = {
        let mut surface = surface.borrow_mut();
        (surface.pixels.take(), surface.palette.take())
    };
    if let Some(pixels) = pixels {
        kernel32::lock().process_heap.free(&mut ctx.memory, pixels);
    }
    // The surface's palette attachment held a reference on the object.
    if let Some(palette) = palette {
        release_palette_ref(ctx, &palette);
    }
    // Free every interface-pointer block that names the dead surface; a
    // cross-version QueryInterface may have created several aliases.
    let aliases: Vec<u32> = state()
        .surf
        .borrow()
        .iter()
        .filter_map(|(&addr, s)| Rc::ptr_eq(s, &surface).then_some(addr))
        .collect();
    state()
        .surf
        .borrow_mut()
        .retain(|_, s| !Rc::ptr_eq(s, &surface));
    crate::ddraw::d3d7::bump_rast_epoch();
    let kernel32 = kernel32::lock();
    for alias in aliases {
        kernel32.process_heap.free(&mut ctx.memory, alias);
    }
    0
}

/// Snapshot the live surface objects — one entry per object regardless of
/// how many interface pointers `QueryInterface` handed out for it. Callers
/// re-check `refs` before use: an enumeration callback may release a
/// surface mid-walk.
pub(crate) fn live_surfaces() -> Vec<Rc<RefCell<Surface>>> {
    let mut out: Vec<Rc<RefCell<Surface>>> = Vec::new();
    for surface in state().surf.borrow().values() {
        if out.iter().any(|s| Rc::ptr_eq(s, surface)) {
            continue;
        }
        out.push(surface.clone());
    }
    out
}

/// Shared body for surface `SetPalette`: attaches the palette object behind
/// `lpDDPalette`, holding a reference on it for the attachment's lifetime
/// and dropping the reference on any palette it replaces.
pub(crate) fn set_palette(ctx: &mut Context, this: u32, lpDDPalette: u32) -> DD {
    let palette = {
        let palettes = state().palette.borrow();
        match palettes.get(&lpDDPalette) {
            Some(palette) => palette.clone(),
            None => return DD::ERR_INVALIDPARAMS,
        }
    };
    let surface = {
        let surfaces = state().surf.borrow();
        match surfaces.get(&this) {
            Some(surface) => surface.clone(),
            None => return DD::ERR_INVALIDPARAMS,
        }
    };
    palette.borrow_mut().refs += 1;
    let old = surface.borrow_mut().palette.replace(palette);
    if let Some(old) = old {
        release_palette_ref(ctx, &old);
    }
    DD::OK
}

/// Drop one object reference on `palette` held by a surface attachment:
/// when the count reaches zero the palette's map entry and interface
/// block are freed.
pub(crate) fn release_palette_ref(ctx: &mut Context, palette: &Rc<RefCell<Palette>>) {
    let remaining = {
        let mut palette = palette.borrow_mut();
        palette.refs = palette.refs.saturating_sub(1);
        palette.refs
    };
    if remaining > 0 {
        return;
    }
    let addr = state()
        .palette
        .borrow()
        .iter()
        .find_map(|(&addr, p)| Rc::ptr_eq(p, palette).then_some(addr));
    if let Some(addr) = addr {
        state().palette.borrow_mut().remove(&addr);
        kernel32::lock().process_heap.free(&mut ctx.memory, addr);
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
    dst_color_key: Option<ColorKey>,
) -> DD {
    let (src_rc, dst_rc) = {
        let surfaces = state().surf.borrow();
        let (Some(src), Some(dst)) = (surfaces.get(&src_ptr), surfaces.get(&dst_ptr)) else {
            return DD::ERR_INVALIDPARAMS;
        };
        (src.clone(), dst.clone())
    };

    // THESEUS_SRC_DUMP=<path> writes the Nth full-screen blit's raw source
    // pixels as a PPM (N from THESEUS_SRC_DUMP_AT), for comparing what the
    // game drew with what the screen shows.
    if let Some(path) = crate::ddraw::d3d7::ENV_KNOBS.src_dump.as_deref() {
        let src = src_rc.borrow();
        if let (Some(addr), 2) = (src.pixels, src.bytes_per_pixel)
            && src.width == 640
            && src.height == 480
        {
            static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let at = crate::ddraw::d3d7::ENV_KNOBS.src_dump_at;
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            log::warn!("src blit[{n}]: src={src_ptr:#x} dst={dst_ptr:#x}");
            if n == at {
                log::warn!("src dump: src={src_ptr:#x} pixels={addr:#x} dst={dst_ptr:#x}");
                let (w, h) = (src.width, src.height);
                let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
                for i in 0..(w * h) {
                    let p = ctx.memory.read::<u16>(addr + i * 2);
                    out.push((((p >> 11) & 0x1f) << 3) as u8);
                    out.push((((p >> 5) & 0x3f) << 2) as u8);
                    out.push(((p & 0x1f) << 3) as u8);
                }
                let _ = std::fs::write(path, out);
            }
        }
    }

    let (saddr, sstride, srect, row_bytes, row_count, src_fmt) = {
        let mut src = src_rc.borrow_mut();
        let Some(addr) = src.lock(&mut ctx.memory) else {
            return DD::ERR_OUTOFMEMORY;
        };
        let bpp = src.bytes_per_pixel;
        let stride = src.width * bpp;
        let rect = src_rect
            .unwrap_or_else(|| RECT::from_size(src.width, src.height))
            .clip_to_size(src.width, src.height);
        let row_bytes = ((rect.right - rect.left).max(0) as u32 * bpp) as usize;
        let row_count = (rect.bottom - rect.top).max(0) as usize;
        (
            addr,
            stride,
            rect,
            row_bytes,
            row_count,
            PixelFmt::new(&src),
        )
    };

    let mut dst = dst_rc.borrow_mut();
    let dst_fmt = PixelFmt::new(&dst);
    let Some(addr) = dst.lock(&mut ctx.memory) else {
        return DD::ERR_OUTOFMEMORY;
    };
    let want = dst_rect.unwrap_or_else(|| RECT::from_size(dst.width, dst.height));
    let rect = want.clip_to_size(dst.width, dst.height);
    let pitch = dst.width * dst_fmt.bpp as u32;
    // Plain same-format blit: copy src→dst rows directly instead of
    // staging the whole source region through a per-call Vec. The
    // staged path still handles stretching, color keys, and overlapping
    // regions (the stage is a snapshot; copy_within would smear them).
    if src_fmt.same_layout(&dst_fmt)
        && dst_color_key.is_none()
        && (want.right - want.left).max(0) as usize == row_bytes / src_fmt.bpp
        && (want.bottom - want.top).max(0) as usize == row_count
        && dst_range_valid(&ctx.memory, addr, pitch, src_fmt.bpp as u32, &rect)
    {
        let bpp = src_fmt.bpp as u32;
        let skip_x = (rect.left - want.left).max(0) as usize * bpp as usize;
        let skip_y = (rect.top - want.top).max(0) as usize;
        let copy_bytes = row_bytes
            .saturating_sub(skip_x)
            .min(((rect.right - rect.left).max(0) as u32 * bpp) as usize);
        let copy_rows = row_count
            .saturating_sub(skip_y)
            .min((rect.bottom - rect.top).max(0) as usize);
        if copy_bytes == 0 || copy_rows == 0 {
            dst.present(&mut ctx.memory);
            return DD::OK;
        }
        let src_lo = saddr
            + (srect.top as u32 + skip_y as u32) * sstride
            + srect.left as u32 * bpp
            + skip_x as u32;
        let dst_lo = addr + rect.top as u32 * pitch + rect.left as u32 * bpp;
        let src_hi = src_lo + (copy_rows as u32 - 1) * sstride + copy_bytes as u32;
        let dst_hi = dst_lo + (copy_rows as u32 - 1) * pitch + copy_bytes as u32;
        if src_hi <= dst_lo || dst_hi <= src_lo {
            // A same-format blit to a non-primary surface rides the
            // deferred raster queue as a row-copy job — per-class order
            // places it exactly between the draws queued before and
            // after this call, so the emulation thread keeps running
            // instead of draining the queue here. Window surfaces stay
            // synchronous: `present` must see the pixels right away.
            if !matches!(dst.target, Target::Window(_))
                && crate::ddraw::d3d7::defer_blit(
                    &mut ctx.memory,
                    src_lo,
                    srect.top as u32 + skip_y as u32,
                    sstride,
                    dst_lo,
                    pitch,
                    rect.top as u32,
                    copy_bytes as u32,
                    copy_rows as u32,
                    bpp,
                    color_key.map(|k| (k.low, k.high)),
                )
            {
                return DD::OK;
            }
            if color_key.is_none() {
                crate::ddraw::d3d7::flush_raster_at(&mut ctx.memory, "blt");
                let mem = &mut ctx.memory.bytes;
                if sstride == copy_bytes as u32 && pitch == copy_bytes as u32 {
                    // Rows are back-to-back on both sides — the whole rect is
                    // one contiguous copy (e.g. a full-screen composite).
                    let total = copy_bytes * copy_rows;
                    let (s, d) = (src_lo as usize, dst_lo as usize);
                    if s + total > mem.len() || d + total > mem.len() {
                        return DD::ERR_INVALIDPARAMS;
                    }
                    mem.copy_within(s..s + total, d);
                } else {
                    for i in 0..copy_rows as u32 {
                        let s = (src_lo + i * sstride) as usize;
                        let d = (dst_lo + i * pitch) as usize;
                        if s + copy_bytes > mem.len() || d + copy_bytes > mem.len() {
                            return DD::ERR_INVALIDPARAMS;
                        }
                        mem.copy_within(s..s + copy_bytes, d);
                    }
                }
                dst.present(&mut ctx.memory);
                return DD::OK;
            }
            // Keyed blits that can't defer fall to the staged snapshot.
        }
        // Overlapping regions fall through to the staged snapshot.
    }

    // The staged path reads and writes guest pixels synchronously —
    // queued raster work must land first. (BltFast's caller no longer
    // flushes up front; the deferred plain path skips this entirely.)
    crate::ddraw::d3d7::flush_raster_at(&mut ctx.memory, "blt");

    let mut rows = Vec::with_capacity(row_bytes * row_count);
    for y in srect.top..srect.bottom {
        let start = saddr + y as u32 * sstride + srect.left as u32 * src_fmt.bpp as u32;
        let Some(row) = ctx
            .memory
            .bytes
            .get(start as usize..start as usize + row_bytes)
        else {
            return DD::ERR_INVALIDPARAMS;
        };
        rows.extend_from_slice(row);
    }

    let result = if src_fmt.same_layout(&dst_fmt) {
        write_blit(
            &mut ctx.memory,
            addr,
            dst.width * src_fmt.bpp as u32,
            &want,
            &rect,
            &rows,
            row_bytes / src_fmt.bpp,
            row_count,
            src_fmt.bpp as u32,
            color_key,
            dst_color_key,
        )
    } else {
        write_blit_convert(
            &mut ctx.memory,
            addr,
            dst.width * dst_fmt.bpp as u32,
            &want,
            &rect,
            &rows,
            row_bytes / src_fmt.bpp,
            row_count,
            &src_fmt,
            &dst_fmt,
            color_key,
            dst_color_key,
        )
    };
    dst.present(&mut ctx.memory);
    result
}

/// One pixel's little-endian value for color-key comparison and format
/// conversion.
fn pixel_value(pixel: &[u8], bpp: u32) -> Option<u32> {
    if !(1..=4).contains(&bpp) {
        return None;
    }
    Some(
        pixel
            .get(..bpp as usize)?
            .iter()
            .enumerate()
            .fold(0u32, |v, (i, b)| v | (*b as u32) << (8 * i)),
    )
}

/// A surface's pixel layout for cross-format blits: the DDPIXELFORMAT
/// channel masks for RGB formats, plus a copy of the palette for indexed
/// surfaces.
struct PixelFmt {
    bpp: usize,
    /// DDPF_RGB: the channel masks describe red/green/blue/alpha (as
    /// opposed to a z-buffer or FourCC layout).
    rgb: bool,
    r: u32,
    g: u32,
    b: u32,
    a: u32,
    /// The surface's palette entries, needed to decode indexed pixels.
    palette: Option<Vec<PALETTEENTRY>>,
}

impl PixelFmt {
    fn new(surface: &Surface) -> PixelFmt {
        PixelFmt {
            bpp: surface.bytes_per_pixel as usize,
            rgb: surface.pixel_format.dwFlags & 0x40 != 0,
            r: surface.pixel_format.dwRBitMask,
            g: surface.pixel_format.dwGBitMask,
            b: surface.pixel_format.dwBBitMask,
            a: surface.pixel_format.dwRGBAlphaBitMask,
            palette: surface.palette.as_ref().map(|p| p.borrow().entries.clone()),
        }
    }

    /// Whether pixels can be copied verbatim: same depth and, for RGB
    /// formats, the same channel masks. Indexed-to-indexed blits copy
    /// palette indices verbatim; DirectDraw does not remap between
    /// palettes.
    fn same_layout(&self, other: &PixelFmt) -> bool {
        self.bpp == other.bpp
            && (self.bpp == 1
                || !self.rgb && !other.rgb
                || (self.r, self.g, self.b, self.a) == (other.r, other.g, other.b, other.a))
    }

    /// Whether a blit can convert to or from this format: an indexed
    /// surface needs its palette, deeper surfaces need RGB channel masks.
    fn convertible(&self) -> bool {
        if self.bpp == 1 {
            self.palette.is_some()
        } else {
            self.rgb
        }
    }

    /// Decode one pixel to 8-bit RGBA. `None` when the format is not
    /// decodable — a paletteless indexed pixel or a short slice.
    fn decode(&self, pixel: &[u8]) -> Option<(u8, u8, u8, u8)> {
        let v = pixel_value(pixel, self.bpp as u32)?;
        if self.bpp == 1 {
            let e = self.palette.as_deref()?.get(v as usize);
            return e.map(|e| (e.peRed, e.peGreen, e.peBlue, 255));
        }
        Some((
            mask_to_u8(v, self.r, 0),
            mask_to_u8(v, self.g, 0),
            mask_to_u8(v, self.b, 0),
            mask_to_u8(v, self.a, 255),
        ))
    }

    /// Encode 8-bit RGBA as this format's raw pixel value. `None` for a
    /// paletteless indexed destination.
    fn encode(&self, rgba: (u8, u8, u8, u8)) -> Option<u32> {
        if self.bpp == 1 {
            let (r, g, b) = (i32::from(rgba.0), i32::from(rgba.1), i32::from(rgba.2));
            return self
                .palette
                .as_deref()?
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| {
                    let (dr, dg, db) = (
                        i32::from(e.peRed) - r,
                        i32::from(e.peGreen) - g,
                        i32::from(e.peBlue) - b,
                    );
                    dr * dr + dg * dg + db * db
                })
                .map(|(i, _)| i as u32);
        }
        Some(
            u8_to_mask(rgba.0, self.r)
                | u8_to_mask(rgba.1, self.g)
                | u8_to_mask(rgba.2, self.b)
                | u8_to_mask(rgba.3, self.a),
        )
    }
}

/// Scale a DDPIXELFORMAT channel out of `v` to 8 bits; `default` when the
/// format has no such channel (alpha on an opaque format reads as 255).
fn mask_to_u8(v: u32, mask: u32, default: u8) -> u8 {
    if mask == 0 {
        return default;
    }
    let max = (1u64 << mask.count_ones()) - 1;
    ((((v & mask) >> mask.trailing_zeros()) as u64 * 255 + max / 2) / max) as u8
}

/// Scale an 8-bit channel into a DDPIXELFORMAT mask position.
fn u8_to_mask(v: u8, mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let max = (1u64 << mask.count_ones()) - 1;
    ((((v as u64) * max + 127) / 255) as u32) << mask.trailing_zeros() & mask
}

/// Whether a `rect` worth of pixels starting at `addr` with `pitch` bytes per
/// row and `bpp` bytes per pixel fits entirely in emulated memory.
fn dst_range_valid(memory: &Memory, addr: u32, pitch: u32, bpp: u32, rect: &RECT) -> bool {
    if rect.left >= rect.right || rect.top >= rect.bottom {
        return true;
    }
    let last_row = (rect.bottom as u64 - 1) * pitch as u64;
    let last_col = rect.right as u64 * bpp as u64;
    let Some(end) = (addr as u64).checked_add(last_row + last_col) else {
        return false;
    };
    end as usize <= memory.bytes.len()
}

/// Write the staged source rows into a destination surface. `want` is the
/// requested destination rect, already clipped to `rect`; a different-size
/// `want` stretches the source nearest-neighbor, matching what `Blt` does
/// with unequal `lpSrcRect`/`lpDestRect`. A `dst_color_key` writes only
/// where the existing destination pixel is inside the key range.
#[allow(clippy::too_many_arguments)]
fn write_blit(
    memory: &mut Memory,
    addr: u32,
    pitch: u32,
    want: &RECT,
    rect: &RECT,
    rows: &[u8],
    src_w: usize,
    src_h: usize,
    bpp: u32,
    color_key: Option<ColorKey>,
    dst_color_key: Option<ColorKey>,
) -> DD {
    if !dst_range_valid(memory, addr, pitch, bpp, rect) {
        return DD::ERR_INVALIDPARAMS;
    }
    let row_bytes = src_w * bpp as usize;
    // Widen before subtracting: a guest rect's edges can be far enough
    // apart to overflow i32.
    let dst_w = (want.right as i64 - want.left as i64).max(0);
    let dst_h = (want.bottom as i64 - want.top as i64).max(0);
    if dst_w as usize != src_w || dst_h as usize != src_h {
        if dst_w <= 0 || dst_h <= 0 || src_w == 0 || src_h == 0 {
            return DD::OK;
        }
        let bpp = bpp as usize;
        // sx steps by src_w/dst_w plus a Bresenham carry of the remainder
        // — the same floor((dx-want.left)*src_w/dst_w) sequence the naive
        // form computes, without a divide per pixel.
        let (qx, rx) = (src_w as i64 / dst_w, src_w as i64 % dst_w);
        let n0x = (rect.left as i64 - want.left as i64) * src_w as i64;
        let sx0 = n0x / dst_w;
        for dy in rect.top..rect.bottom {
            let sy = ((dy as i64 - want.top as i64) * src_h as i64 / dst_h) as usize;
            let d0 = (addr + dy as u32 * pitch + rect.left as u32 * bpp as u32) as usize;
            let wide = (rect.right - rect.left).max(0) as usize * bpp;
            let Some(dst_row) = memory.bytes.get_mut(d0..d0 + wide) else {
                continue;
            };
            let mut sx = sx0 as usize;
            let mut cx = (n0x % dst_w) as usize;
            for dx_off in 0..(rect.right - rect.left).max(0) as usize {
                let start = sy * row_bytes + sx * bpp;
                sx += qx as usize;
                cx += rx as usize;
                if cx >= dst_w as usize {
                    sx += 1;
                    cx -= dst_w as usize;
                }
                let pixel = rows.get(start..).and_then(|b| b.get(..bpp));
                let Some(pixel) = pixel else {
                    continue;
                };
                if let Some(key) = &color_key {
                    let Some(value) = pixel_value(pixel, bpp as u32) else {
                        log::warn!("colorkey blit at {bpp} bytes per pixel");
                        return DD::OK;
                    };
                    if key.matches(value) {
                        continue;
                    }
                }
                let dp = &mut dst_row[dx_off * bpp..dx_off * bpp + bpp];
                if let Some(key) = &dst_color_key {
                    let Some(value) = pixel_value(dp, bpp as u32) else {
                        continue;
                    };
                    if !key.matches(value) {
                        continue;
                    }
                }
                dp.copy_from_slice(pixel);
            }
        }
        return DD::OK;
    }

    // Whatever the clip took off the top and left has to come off the
    // source as well, otherwise the image slides instead of being cropped.
    let skip_x = (rect.left as i64 - want.left as i64).max(0) as usize * bpp as usize;
    let skip_y = (rect.top as i64 - want.top as i64).max(0) as usize;
    let copy_bytes = row_bytes
        .saturating_sub(skip_x)
        .min(((rect.right - rect.left).max(0) as u32 * bpp) as usize);
    let copy_rows = src_h
        .saturating_sub(skip_y)
        .min((rect.bottom - rect.top).max(0) as usize);
    // A `want` edge far outside the destination can push the source skip
    // past the end of the staged rows; with nothing to write the loop is a
    // no-op, and computing its slice index would panic instead.
    if copy_bytes == 0 || copy_rows == 0 {
        return DD::OK;
    }
    for i in 0..copy_rows {
        let dst_start = addr + (rect.top + i as i32) as u32 * pitch + rect.left as u32 * bpp;
        let row_start = (i + skip_y) * row_bytes + skip_x;
        let row = rows.get(row_start..).and_then(|b| b.get(..copy_bytes));
        let Some(row) = row else {
            continue;
        };
        match (color_key, dst_color_key) {
            (None, None) => memory.write_bytes(dst_start, row),
            (src_key, dst_key) => {
                // Write through one row slice instead of a per-pixel
                // Memory::write — each write_bytes would pay the full
                // access+bounds check for a 2-byte copy.
                let d0 = dst_start as usize;
                let Some(dst_row) = memory.bytes.get_mut(d0..d0 + copy_bytes) else {
                    continue;
                };
                for (pixel, dp) in row
                    .chunks_exact(bpp as usize)
                    .zip(dst_row.chunks_exact_mut(bpp as usize))
                {
                    if let Some(key) = &src_key {
                        let Some(value) = pixel_value(pixel, bpp) else {
                            log::warn!("colorkey blit at {bpp} bytes per pixel");
                            return DD::OK;
                        };
                        if key.matches(value) {
                            continue;
                        }
                    }
                    if let Some(key) = &dst_key {
                        let Some(value) = pixel_value(dp, bpp) else {
                            continue;
                        };
                        if !key.matches(value) {
                            continue;
                        }
                    }
                    dp.copy_from_slice(pixel);
                }
            }
        }
    }
    DD::OK
}

/// Write staged source rows into a destination surface of a different
/// format, converting each pixel through 8-bit RGBA. Handles the same
/// clipping, stretching, and color keys as `write_blit`; the per-pixel
/// conversion cost is only paid on cross-format blits.
#[allow(clippy::too_many_arguments)]
fn write_blit_convert(
    memory: &mut Memory,
    addr: u32,
    pitch: u32,
    want: &RECT,
    rect: &RECT,
    rows: &[u8],
    src_w: usize,
    src_h: usize,
    src: &PixelFmt,
    dst: &PixelFmt,
    color_key: Option<ColorKey>,
    dst_color_key: Option<ColorKey>,
) -> DD {
    if !src.convertible() || !dst.convertible() {
        log::warn!(
            "blit between unconvertible pixel formats ({}bpp -> {}bpp)",
            src.bpp * 8,
            dst.bpp * 8
        );
        return DD::OK;
    }
    if !dst_range_valid(memory, addr, pitch, dst.bpp as u32, rect) {
        return DD::ERR_INVALIDPARAMS;
    }
    let dst_w = (want.right as i64 - want.left as i64).max(0);
    let dst_h = (want.bottom as i64 - want.top as i64).max(0);
    if dst_w <= 0 || dst_h <= 0 || src_w == 0 || src_h == 0 {
        return DD::OK;
    }
    let src_row_bytes = src_w * src.bpp;
    // Same Bresenham stepping as write_blit's stretch path: sx follows
    // floor((dx-want.left)*src_w/dst_w) without a per-pixel divide.
    let (qx, rx) = (src_w as i64 / dst_w, src_w as i64 % dst_w);
    let n0x = (rect.left as i64 - want.left as i64) * src_w as i64;
    let sx0 = n0x / dst_w;
    for dy in rect.top..rect.bottom {
        let sy = ((dy as i64 - want.top as i64) * src_h as i64 / dst_h) as usize;
        let d0 = (addr + dy as u32 * pitch + rect.left as u32 * dst.bpp as u32) as usize;
        let wide = (rect.right - rect.left).max(0) as usize * dst.bpp;
        let Some(dst_row) = memory.bytes.get_mut(d0..d0 + wide) else {
            continue;
        };
        let mut sx = sx0 as usize;
        let mut cx = (n0x % dst_w) as usize;
        for dp in dst_row.chunks_exact_mut(dst.bpp) {
            let start = sy * src_row_bytes + sx * src.bpp;
            sx += qx as usize;
            cx += rx as usize;
            if cx >= dst_w as usize {
                sx += 1;
                cx -= dst_w as usize;
            }
            let Some(pixel) = rows.get(start..).and_then(|b| b.get(..src.bpp)) else {
                continue;
            };
            if let Some(key) = &color_key {
                let Some(value) = pixel_value(pixel, src.bpp as u32) else {
                    log::warn!("colorkey blit at {} bytes per pixel", src.bpp);
                    return DD::OK;
                };
                if key.matches(value) {
                    continue;
                }
            }
            if let Some(key) = &dst_color_key {
                let Some(value) = pixel_value(dp, dst.bpp as u32) else {
                    continue;
                };
                if !key.matches(value) {
                    continue;
                }
            }
            let Some(rgba) = src.decode(pixel) else {
                continue;
            };
            let Some(v) = dst.encode(rgba) else {
                continue;
            };
            dp.copy_from_slice(&v.to_le_bytes()[..dst.bpp]);
        }
    }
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

pub fn surface_dst_color_key(surface: u32) -> Option<ColorKey> {
    let surfaces = state().surf.borrow();
    let key = surfaces.get(&surface)?.borrow().dst_color_key;
    if key.is_none() {
        log::warn!("blit asked for a destination color key, but none is set");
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
    const DDBLT_KEYDEST: u32 = 0x2000;
    const DDBLT_KEYSRC: u32 = 0x8000;
    const DDBLT_KEYDESTOVERRIDE: u32 = 0x0004_0000;
    const DDBLT_KEYSRCOVERRIDE: u32 = 0x0001_0000;
    const DDBLT_WAIT: u32 = 0x0100_0000;
    const KNOWN: u32 = DDBLT_COLORFILL
        | DDBLT_KEYDEST
        | DDBLT_KEYSRC
        | DDBLT_KEYDESTOVERRIDE
        | DDBLT_KEYSRCOVERRIDE
        | DDBLT_WAIT;
    if dwFlags & !KNOWN != 0 {
        log::warn!("Blt: ignoring flags {:#x}", dwFlags & !KNOWN);
    }

    let dst_rect = read_rect(ctx, lpDstRect);
    if dwFlags & DDBLT_COLORFILL != 0 {
        if !guest_range(ctx, lpDDBLTFX, 84) {
            return DD::ERR_INVALIDPARAMS;
        }
        // DDBLTFX.dwFillColor is at offset 80.
        let color = ctx.memory.read::<u32>(lpDDBLTFX + 80);
        log::debug!("Blt colorfill: dst={this:#x} rect={dst_rect:?} color={color:#x}");
        let Some(dst_rc) = state().surf.borrow().get(&this).cloned() else {
            return DD::ERR_INVALIDPARAMS;
        };
        let mut dst = dst_rc.borrow_mut();
        let bpp = dst.bytes_per_pixel;
        let rect = dst_rect
            .unwrap_or_else(|| RECT::from_size(dst.width, dst.height))
            .clip_to_size(dst.width, dst.height);
        let Some(addr) = dst.lock(&mut ctx.memory) else {
            return DD::ERR_OUTOFMEMORY;
        };
        let stride = dst.width * bpp;
        if !dst_range_valid(&ctx.memory, addr, stride, bpp, &rect) {
            return DD::ERR_INVALIDPARAMS;
        }
        for y in rect.top..rect.bottom {
            let start = addr + y as u32 * stride + rect.left as u32 * bpp;
            let width_bytes = ((rect.right - rect.left).max(0) as u32 * bpp) as usize;
            match bpp {
                1 => {
                    if let Some(dst) = ctx
                        .memory
                        .bytes
                        .get_mut(start as usize..)
                        .and_then(|b| b.get_mut(..width_bytes))
                    {
                        dst.fill(color as u8);
                    }
                }
                2 => {
                    for x in 0..(rect.right - rect.left).max(0) as u32 {
                        ctx.memory.write::<u16>(start + x * 2, color as u16);
                    }
                }
                3 => {
                    for x in 0..(rect.right - rect.left).max(0) as u32 {
                        let pixel_start = start + x * 3;
                        if let Some(dst) = ctx
                            .memory
                            .bytes
                            .get_mut(pixel_start as usize..)
                            .and_then(|b| b.get_mut(..3))
                        {
                            dst.copy_from_slice(&color.to_le_bytes()[..3]);
                        }
                    }
                }
                4 => {
                    for x in 0..(rect.right - rect.left).max(0) as u32 {
                        ctx.memory.write::<u32>(start + x * 4, color);
                    }
                }
                _ => {
                    log::warn!("Blt colorfill unsupported bpp {bpp}");
                    return DD::ERR_GENERIC;
                }
            }
        }
        dst.present(&mut ctx.memory);
        return DD::OK;
    }

    let color_key = if dwFlags & DDBLT_KEYSRCOVERRIDE != 0 {
        if !guest_range(ctx, lpDDBLTFX, 100) {
            return DD::ERR_INVALIDPARAMS;
        }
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
    let dst_color_key = if dwFlags & DDBLT_KEYDESTOVERRIDE != 0 {
        if !guest_range(ctx, lpDDBLTFX, 92) {
            return DD::ERR_INVALIDPARAMS;
        }
        // DDBLTFX.ddckDestColorkey sits just before ddckSrcColorkey.
        Some(ColorKey {
            low: ctx.memory.read::<u32>(lpDDBLTFX + 84),
            high: ctx.memory.read::<u32>(lpDDBLTFX + 88),
        })
    } else if dwFlags & DDBLT_KEYDEST != 0 {
        surface_dst_color_key(this)
    } else {
        None
    };

    let src_rect = read_rect(ctx, lpSrcRect);
    log::debug!("Blt: dst={this:#x} src={lpDDSrcSurface:#x} flags={dwFlags:#x}");
    blit_copy(
        ctx,
        this,
        dst_rect,
        lpDDSrcSurface,
        src_rect,
        color_key,
        dst_color_key,
    )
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
    let dst_color_key = if dwTrans & DDBLTFAST_DESTCOLORKEY != 0 {
        surface_dst_color_key(this)
    } else {
        None
    };
    let color_key = if dwTrans & DDBLTFAST_SRCCOLORKEY != 0 {
        surface_src_color_key(lpDDSrcSurface)
    } else {
        None
    };

    let src_rect = read_rect(ctx, lpSrcRect);
    log::debug!("BltFast: dst={this:#x} src={lpDDSrcSurface:#x} ({dwX},{dwY})");
    let (w, h) = match &src_rect {
        Some(r) => ((r.right - r.left).max(0), (r.bottom - r.top).max(0)),
        None => {
            let surfaces = state().surf.borrow();
            let Some(src) = surfaces.get(&lpDDSrcSurface) else {
                return DD::ERR_INVALIDPARAMS;
            };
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
        dst_color_key,
    )
}

pub fn set_color_key(ctx: &mut Context, this: u32, dwFlags: u32, lpDDColorKey: u32) -> DD {
    let key = if lpDDColorKey == 0 {
        None
    } else {
        if !guest_range(ctx, lpDDColorKey, 8) {
            return DD::ERR_INVALIDPARAMS;
        }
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
    }
    log::debug!("SetColorKey: this={this:#x} flags={dwFlags:#x} key={key:?}");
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
    if !guest_range(ctx, lpDDColorKey, 8) {
        return DD::ERR_INVALIDPARAMS;
    }
    ctx.memory.write::<u32>(lpDDColorKey, key.low);
    ctx.memory.write::<u32>(lpDDColorKey + 4, key.high);
    DD::OK
}

/// Allocate a NUL-terminated UTF-16 string on the process heap, for the
/// *W enumeration callbacks.
fn alloc_wstring(ctx: &mut Context, s: &str) -> Option<u32> {
    let units: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    let addr = kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, units.len() as u32 * 2)?;
    for (i, unit) in units.into_iter().enumerate() {
        ctx.memory.write::<u16>(addr + i as u32 * 2, unit);
    }
    Some(addr)
}

/// Allocate a zeroed GUID on the process heap: what the enumerate-ex
/// callbacks receive for the primary display driver.
fn alloc_zeroed_guid(ctx: &mut Context) -> Option<u32> {
    let guid_size = std::mem::size_of::<GUID>();
    let addr = kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, guid_size as u32)?;
    if let Some(dst) = ctx
        .memory
        .bytes
        .get_mut(addr as usize..addr as usize + guid_size)
    {
        dst.fill(0);
    }
    Some(addr)
}

#[win32_derive::dllexport]
pub fn DirectDrawEnumerateW(ctx: &mut Context, lpCallback: u32, lpContext: u32) -> DD {
    // A null-page callback would dispatch to a missing block and halt.
    if lpCallback < 0x1000 {
        return DD::ERR_GENERIC;
    }
    let Some(desc) = alloc_wstring(ctx, "Primary Display Driver") else {
        return DD::ERR_OUTOFMEMORY;
    };
    let Some(name) = alloc_wstring(ctx, "DISPLAY") else {
        kernel32::lock().process_heap.free(&mut ctx.memory, desc);
        return DD::ERR_OUTOFMEMORY;
    };
    let callback = ctx.indirect(lpCallback);
    // LPDDENUMCALLBACKW is (GUID*, desc, name, context); the primary display
    // driver's GUID is NULL.
    ctx.call32_x86(callback, vec![0, desc, name, lpContext]);
    DD::OK
}

#[win32_derive::dllexport]
pub fn DirectDrawEnumerateExW(
    ctx: &mut Context,
    lpCallback: u32,
    lpContext: u32,
    _dwFlags: u32,
) -> DD {
    // A null-page callback would dispatch to a missing block and halt.
    if lpCallback < 0x1000 {
        return DD::ERR_GENERIC;
    }
    let Some(guid_addr) = alloc_zeroed_guid(ctx) else {
        return DD::ERR_OUTOFMEMORY;
    };
    let Some(desc) = alloc_wstring(ctx, "Primary Display Driver") else {
        kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, guid_addr);
        return DD::ERR_OUTOFMEMORY;
    };
    let Some(name) = alloc_wstring(ctx, "DISPLAY") else {
        let kernel32 = kernel32::lock();
        kernel32.process_heap.free(&mut ctx.memory, guid_addr);
        kernel32.process_heap.free(&mut ctx.memory, desc);
        drop(kernel32);
        return DD::ERR_OUTOFMEMORY;
    };
    let callback = ctx.indirect(lpCallback);
    ctx.call32_x86(callback, vec![guid_addr, desc, name, lpContext, 0]);
    DD::OK
}

#[win32_derive::dllexport]
pub fn DirectDrawCreateClipper(
    _ctx: &mut Context,
    _dwFlags: u32,
    _lplpDDClipper: u32,
    _pUnkOuter: u32,
) -> DD {
    DD::ERR_GENERIC
}

#[win32_derive::dllexport]
pub fn GetDXVB(_ctx: &mut Context) -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use super::{
        ColorKey, DirectDraw, PALETTEENTRY, Palette, PixelFmt, RECT, Surface, Target,
        alloc_wstring, alloc_zeroed_guid, blit_copy, expand_palettized, live_surfaces, lock_offset,
        write_blit, write_blit_convert,
    };
    use crate::{
        Ptr,
        ddraw::{
            GUID, state,
            types::{DD, DDPIXELFORMAT, DDSCAPS2, DDSD, DDSURFACEDESC2},
        },
        user32::{HWND, Window},
    };
    use runtime::{BlockCache, CPU, Context, Memory};
    use std::{cell::RefCell, rc::Rc};

    fn context() -> Context {
        Context {
            cpu: CPU::default(),
            thread_handle: 0,
            thread_id: 0,
            memory: Memory::leak_new(0x20_000),
            blocks: &[],
            cache: BlockCache::default(),
        }
    }

    fn entry(r: u8, g: u8, b: u8) -> PALETTEENTRY {
        PALETTEENTRY {
            peRed: r,
            peGreen: g,
            peBlue: b,
            peFlags: 0,
        }
    }

    fn test_window() -> Rc<RefCell<Window>> {
        let host_window: host::Window = unsafe { std::mem::zeroed() };
        Rc::new(RefCell::new(Window {
            hwnd: HWND::from_raw(1),
            style: 0,
            ex_style: 0,
            dirty: false,
            title: "Test".into(),
            enabled: true,
            visible: true,
            user_data: 0,
            hinstance: 0,
            id: 0,
            subclass_proc: None,
            paint_dc: None,
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            host: host_window,
            pixels: None,
            surface: None,
        }))
    }

    #[test]
    fn cooperative_level_null_hwnd_unbinds_the_window() {
        // SetCooperativeLevel(NULL, DDSCL_NORMAL) unbinds the device window.
        let mut ddraw = DirectDraw {
            addr: 0x4321,
            aliases: Vec::new(),
            refs: 1,
            bytes_per_pixel: 2,
            window: Some(test_window()),
        };
        ddraw.set_cooperative_level(HWND::null(), 0x08);
        assert!(ddraw.window.is_none());
    }

    /// A 2x1 surface whose pixels live at `PIXELS` in `ctx.memory`, in the
    /// given 16bpp channel layout.
    fn surf16(pixel_format: DDPIXELFORMAT, target: Rc<RefCell<Window>>) -> Surface {
        Surface {
            addr: 0,
            refs: 1,
            width: 2,
            height: 1,
            bytes_per_pixel: 2,
            target: Target::Window(target),
            primary: None,
            attached: None,
            attachments: Vec::new(),
            pixels: Some(0x2000),
            palette: None,
            clipper: None,
            src_color_key: None,
            dst_color_key: None,
            caps: DDSCAPS2::default(),
            pixel_format,
            private_data: Default::default(),
            uniqueness: 1,
            priority: 0,
            max_lod: 0,
            rgba_scratch: Vec::new(),
            present_scratch: Vec::new(),
        }
    }

    #[test]
    fn dc_rgba_round_trip_uses_the_surfaces_channel_masks() {
        // GetDC exposes a 2bpp surface as an RGBA buffer and ReleaseDC packs
        // it back; both must use the surface's declared masks, not RGB565,
        // or alpha-bearing textures (1555/4444) come back scrambled.
        let mut ctx = context();
        let window = test_window();
        let fmt = |r: u32, g: u32, b: u32, a: u32| DDPIXELFORMAT {
            dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
            dwFlags: 0x41, // DDPF_RGB | DDPF_ALPHAPIXELS
            dwFourCC: 0,
            dwRGBBitCount: 16,
            dwRBitMask: r,
            dwGBitMask: g,
            dwBBitMask: b,
            dwRGBAlphaBitMask: a,
        };
        for (pixfmt, value) in [
            (fmt(0xF800, 0x07E0, 0x001F, 0x0000), 0xACE1u16), // RGB565
            (fmt(0x7C00, 0x03E0, 0x001F, 0x8000), 0xB54Au16), // A1R5G5B5
            (fmt(0x0F00, 0x00F0, 0x000F, 0xF000), 0xF123u16), // A4R4G4B4
        ] {
            let mut surf = surf16(pixfmt, window.clone());
            ctx.memory.write::<u16>(0x2000, value);
            let mut scratch = Vec::new();
            let rgba = surf
                .to_rgba(&ctx.memory, &None, &mut scratch)
                .unwrap()
                .to_vec();
            surf.write_rgba(&mut ctx.memory, &rgba, 0x3000);
            assert_eq!(ctx.memory.read::<u16>(0x3000), value);
        }
    }

    #[test]
    fn get_surface_desc_reports_the_surfaces_pixel_format() {
        // MM2 queries GetSurfaceDesc before uploading textures; the desc must
        // carry the surface's real pixel format or the game packs texels in a
        // layout the sampler cannot read.
        let mut ctx = context();
        let fmt = DDPIXELFORMAT {
            dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
            dwFlags: 0x41, // DDPF_RGB | DDPF_ALPHAPIXELS
            dwFourCC: 0,
            dwRGBBitCount: 16,
            dwRBitMask: 0x0F00,
            dwGBitMask: 0x00F0,
            dwBBitMask: 0x000F,
            dwRGBAlphaBitMask: 0xF000,
        };
        let surf = surf16(fmt.clone(), test_window());
        state()
            .surf
            .borrow_mut()
            .insert(0x5000, Rc::new(RefCell::new(surf)));
        // The caller sets dwSize before the call, as the API requires.
        ctx.memory
            .write::<u32>(0x4000, std::mem::size_of::<DDSURFACEDESC2>() as u32);
        assert_eq!(
            crate::ddraw::IDirectDrawSurface7::GetSurfaceDesc(&mut ctx, 0x5000, 0x4000),
            DD::OK
        );
        let desc = Ptr::<DDSURFACEDESC2>::new(0x4000)
            .read(&ctx.memory)
            .unwrap();
        assert!(desc.dwFlags.contains(DDSD::PIXELFORMAT | DDSD::CAPS));
        assert_eq!(desc.ddpfPixelFormat.dwRBitMask, 0x0F00);
        assert_eq!(desc.ddpfPixelFormat.dwRGBAlphaBitMask, 0xF000);
        assert!(desc.dwFlags.contains(DDSD::LPSURFACE | DDSD::PITCH));
        assert_eq!(desc.lpSurface, 0x2000);
        assert_eq!(desc.lPitch_dwLinearSize, 4);
        state().surf.borrow_mut().remove(&0x5000);
        crate::ddraw::d3d7::bump_rast_epoch();
    }

    #[test]
    fn ddraw_object_is_dropped_on_the_last_release() {
        let mut ctx = context();
        *state().ddraw.borrow_mut() = Some(DirectDraw {
            addr: 0x4321,
            aliases: Vec::new(),
            refs: 1,
            bytes_per_pixel: 2,
            window: None,
        });
        assert_eq!(crate::ddraw::IDirectDraw7::AddRef(&mut ctx, 0x4321), 2);
        assert_eq!(crate::ddraw::IDirectDraw7::Release(&mut ctx, 0x4321), 1);
        assert_eq!(crate::ddraw::IDirectDraw7::Release(&mut ctx, 0x4321), 0);
        assert!(state().ddraw.borrow().is_none());
        // Releasing a dead or unknown pointer is a no-op.
        assert_eq!(crate::ddraw::IDirectDraw7::Release(&mut ctx, 0x4321), 0);
        assert_eq!(crate::ddraw::IDirectDraw7::Release(&mut ctx, 0x9999), 0);
    }

    #[test]
    fn get_dd_interface_addrefs() {
        // IDirectDrawSurface7::GetDDInterface returns the DirectDraw pointer
        // and AddRefs it.
        let mut ctx = context();
        const DDRAW: u32 = 0x4321;
        const PPV: u32 = 0x1000;
        *state().ddraw.borrow_mut() = Some(DirectDraw {
            addr: DDRAW,
            aliases: Vec::new(),
            refs: 1,
            bytes_per_pixel: 2,
            window: None,
        });
        assert_eq!(
            crate::ddraw::IDirectDrawSurface7::GetDDInterface(&mut ctx, 0x5000, PPV),
            DD::OK
        );
        assert_eq!(ctx.memory.try_read::<u32>(PPV), Some(DDRAW));
        assert_eq!(state().ddraw.borrow().as_ref().unwrap().refs, 2);

        // A null output pointer is rejected.
        assert_eq!(
            crate::ddraw::IDirectDrawSurface7::GetDDInterface(&mut ctx, 0x5000, 0),
            DD::ERR_INVALIDPARAMS
        );

        // With no DirectDraw object, the call reports NOTFOUND.
        state().ddraw.borrow_mut().take();
        assert_eq!(
            crate::ddraw::IDirectDrawSurface7::GetDDInterface(&mut ctx, 0x5000, PPV),
            DD::ERR_NOTFOUND
        );
    }

    #[test]
    fn get_gdi_surface_returns_not_found_without_a_matching_primary() {
        // GetGDISurface must not return an arbitrary window surface; when the
        // DirectDraw object has no bound window or there is no matching primary
        // surface, it reports DDERR_NOTFOUND.
        let mut ctx = context();
        let ddraw_addr = 0x4321;
        *state().ddraw.borrow_mut() = Some(DirectDraw {
            addr: ddraw_addr,
            aliases: Vec::new(),
            refs: 1,
            bytes_per_pixel: 2,
            window: None,
        });
        assert_eq!(
            crate::ddraw::IDirectDraw7::GetGDISurface(&mut ctx, ddraw_addr, 0x4000),
            DD::ERR_NOTFOUND
        );
        state().ddraw.borrow_mut().take();
    }

    #[test]
    fn lock_offset_points_at_the_regions_first_pixel() {
        let mut ctx = context();
        // A 4x4 surface at 0x4000 with 4 bytes per pixel has a 16-byte pitch.
        ctx.memory.write(
            0x1000,
            RECT {
                left: 1,
                top: 2,
                right: 3,
                bottom: 4,
            },
        );
        // No rect locks the whole surface.
        assert_eq!(lock_offset(&ctx, 0, 4, 4, 4, 0x4000), Some(0x4000));
        // The region's first pixel is top*pitch + left*bpp into the surface.
        assert_eq!(
            lock_offset(&ctx, 0x1000, 4, 4, 4, 0x4000),
            Some(0x4000 + 2 * 16 + 4)
        );
        // A rect entirely outside the surface clamps to an in-bounds address.
        ctx.memory.write(
            0x1000,
            RECT {
                left: -5,
                top: 90,
                right: -1,
                bottom: 99,
            },
        );
        assert_eq!(
            lock_offset(&ctx, 0x1000, 4, 4, 4, 0x4000),
            Some(0x4000 + 4 * 16)
        );
        // An unreadable rect is an error, not the base pointer.
        let oob = ctx.memory.bytes.len() as u32;
        assert_eq!(lock_offset(&ctx, oob, 4, 4, 4, 0x4000), None);
    }

    #[test]
    fn write_blit_stretches_a_different_size_rect() {
        let mut ctx = context();
        // A 2x1 32bpp source stretched into a 4x1 destination rect doubles
        // each pixel.
        let rows = [0x11, 0, 0, 0, 0x22, 0, 0, 0];
        let want = RECT {
            left: 0,
            top: 0,
            right: 4,
            bottom: 1,
        };
        let rect = want.clip_to_size(4, 1);
        assert_eq!(
            write_blit(
                &mut ctx.memory,
                0x4000,
                16,
                &want,
                &rect,
                &rows,
                2,
                1,
                4,
                None,
                None
            ),
            DD::OK
        );
        assert_eq!(ctx.memory.read::<u32>(0x4000), 0x11);
        assert_eq!(ctx.memory.read::<u32>(0x4004), 0x11);
        assert_eq!(ctx.memory.read::<u32>(0x4008), 0x22);
        assert_eq!(ctx.memory.read::<u32>(0x400c), 0x22);
    }

    #[test]
    fn write_blit_destination_color_key_writes_only_matching_pixels() {
        let mut ctx = context();
        let rows = [0x11, 0, 0, 0, 0x22, 0, 0, 0];
        let want = RECT {
            left: 0,
            top: 0,
            right: 2,
            bottom: 1,
        };
        let rect = want.clip_to_size(2, 1);
        ctx.memory.write::<u32>(0x4000, 0xaa);
        ctx.memory.write::<u32>(0x4004, 0xbb);
        // Only the 0xaa pixel is inside the key range, so only it is
        // replaced.
        let key = Some(ColorKey {
            low: 0xaa,
            high: 0xaa,
        });
        assert_eq!(
            write_blit(
                &mut ctx.memory,
                0x4000,
                8,
                &want,
                &rect,
                &rows,
                2,
                1,
                4,
                None,
                key
            ),
            DD::OK
        );
        assert_eq!(ctx.memory.read::<u32>(0x4000), 0x11);
        assert_eq!(ctx.memory.read::<u32>(0x4004), 0xbb);
    }

    #[test]
    fn write_blit_clips_a_far_offscreen_rect_without_panicking() {
        let mut ctx = context();
        // A same-size blit whose unclipped destination sits far off the
        // left edge must crop to nothing instead of indexing the staged
        // source rows past their end.
        let rows = [0x11, 0, 0, 0, 0x22, 0, 0, 0];
        let want = RECT {
            left: -1_000_000,
            top: 0,
            right: -999_998,
            bottom: 1,
        };
        let rect = want.clip_to_size(4, 1);
        assert_eq!(
            write_blit(
                &mut ctx.memory,
                0x4000,
                16,
                &want,
                &rect,
                &rows,
                2,
                1,
                4,
                None,
                None
            ),
            DD::OK
        );
        assert_eq!(ctx.memory.read::<u32>(0x4000), 0);
    }

    /// Insert a `w`x`h` 16bpp surface at guest `pixels` under map key `addr`.
    fn surf_at(addr: u32, pixels: u32, w: u32, h: u32) {
        let mut s = surf16(rgb565_dd(), test_window());
        s.width = w;
        s.height = h;
        s.pixels = Some(pixels);
        state()
            .surf
            .borrow_mut()
            .insert(addr, Rc::new(RefCell::new(s)));
        crate::ddraw::d3d7::bump_rast_epoch();
    }

    fn rgb565_dd() -> DDPIXELFORMAT {
        DDPIXELFORMAT {
            dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
            dwFlags: 0x40, // DDPF_RGB
            dwFourCC: 0,
            dwRGBBitCount: 16,
            dwRBitMask: 0xF800,
            dwGBitMask: 0x07E0,
            dwBBitMask: 0x001F,
            dwRGBAlphaBitMask: 0,
        }
    }

    #[test]
    fn blit_copy_plain_same_format_copies_direct() {
        let mut ctx = context();
        // Two disjoint 4x4 surfaces; the direct path must land every
        // source pixel at the matching destination offset.
        surf_at(0x5000, 0x2000, 4, 4);
        surf_at(0x6000, 0x4000, 4, 4);
        for i in 0..16u32 {
            ctx.memory.write::<u16>(0x2000 + i * 2, 0x8000 + i as u16);
        }
        assert_eq!(
            blit_copy(&mut ctx, 0x6000, None, 0x5000, None, None, None),
            DD::OK
        );
        for i in 0..16u32 {
            assert_eq!(ctx.memory.read::<u16>(0x4000 + i * 2), 0x8000 + i as u16);
        }
        // A sub-rect blit clips both source and destination.
        for i in 0..16u32 {
            ctx.memory.write::<u16>(0x4000 + i * 2, 0);
        }
        let src_rc = RECT {
            left: 1,
            top: 1,
            right: 3,
            bottom: 2,
        };
        let dst_rc = RECT {
            left: 2,
            top: 2,
            right: 4,
            bottom: 3,
        };
        assert_eq!(
            blit_copy(
                &mut ctx,
                0x6000,
                Some(dst_rc),
                0x5000,
                Some(src_rc),
                None,
                None
            ),
            DD::OK
        );
        // src (1,1)=idx5, (2,1)=idx6 land at dst (2,2)=idx10, (3,2)=idx11.
        assert_eq!(ctx.memory.read::<u16>(0x4000 + 10 * 2), 0x8005);
        assert_eq!(ctx.memory.read::<u16>(0x4000 + 11 * 2), 0x8006);
        assert_eq!(ctx.memory.read::<u16>(0x4000 + 9 * 2), 0);
        state().surf.borrow_mut().clear();
        crate::ddraw::d3d7::bump_rast_epoch();
    }

    #[test]
    fn blit_copy_overlapping_region_snapshots() {
        let mut ctx = context();
        // Same surface, overlapping rects: the staged snapshot semantics
        // must be preserved (a sliding-window copy, not a smear).
        surf_at(0x5000, 0x2000, 4, 4);
        for i in 0..16u32 {
            ctx.memory.write::<u16>(0x2000 + i * 2, 0x4000 + i as u16);
        }
        let src_rc = RECT {
            left: 0,
            top: 0,
            right: 2,
            bottom: 2,
        };
        let dst_rc = RECT {
            left: 1,
            top: 1,
            right: 3,
            bottom: 3,
        };
        assert_eq!(
            blit_copy(
                &mut ctx,
                0x5000,
                Some(dst_rc),
                0x5000,
                Some(src_rc),
                None,
                None
            ),
            DD::OK
        );
        // dst (1,1)=idx5 gets src (0,0)=0x4000; dst (2,2)=idx10 gets src
        // (1,1) — the ORIGINAL idx5 value (snapshot, not the copied one).
        assert_eq!(ctx.memory.read::<u16>(0x2000 + 5 * 2), 0x4000);
        assert_eq!(ctx.memory.read::<u16>(0x2000 + 10 * 2), 0x4005);
        state().surf.borrow_mut().clear();
        crate::ddraw::d3d7::bump_rast_epoch();
    }

    fn rgb565() -> PixelFmt {
        PixelFmt {
            bpp: 2,
            rgb: true,
            r: 0xF800,
            g: 0x07E0,
            b: 0x001F,
            a: 0,
            palette: None,
        }
    }

    #[test]
    fn write_blit_convert_expands_indexed_pixels_to_565() {
        let mut ctx = context();
        let src = PixelFmt {
            bpp: 1,
            rgb: false,
            r: 0,
            g: 0,
            b: 0,
            a: 0,
            palette: Some(vec![entry(255, 0, 0), entry(0, 255, 0)]),
        };
        let rows = [0u8, 1];
        let want = RECT {
            left: 0,
            top: 0,
            right: 2,
            bottom: 1,
        };
        let rect = want.clip_to_size(2, 1);
        assert_eq!(
            write_blit_convert(
                &mut ctx.memory,
                0x4000,
                4,
                &want,
                &rect,
                &rows,
                2,
                1,
                &src,
                &rgb565(),
                None,
                None
            ),
            DD::OK
        );
        assert_eq!(ctx.memory.read::<u16>(0x4000), 0xF800);
        assert_eq!(ctx.memory.read::<u16>(0x4002), 0x07E0);
    }

    #[test]
    fn write_blit_convert_repositions_channels_to_32bpp() {
        let mut ctx = context();
        // ARGB8888: alpha in the top byte, red next.
        let dst = PixelFmt {
            bpp: 4,
            rgb: true,
            r: 0x00FF_0000,
            g: 0x0000_FF00,
            b: 0x0000_00FF,
            a: 0xFF00_0000,
            palette: None,
        };
        // A single 565 red pixel.
        let rows = 0xF800u16.to_le_bytes();
        let want = RECT {
            left: 0,
            top: 0,
            right: 1,
            bottom: 1,
        };
        let rect = want.clip_to_size(1, 1);
        assert_eq!(
            write_blit_convert(
                &mut ctx.memory,
                0x4000,
                4,
                &want,
                &rect,
                &rows,
                1,
                1,
                &rgb565(),
                &dst,
                None,
                None
            ),
            DD::OK
        );
        assert_eq!(ctx.memory.read::<u32>(0x4000), 0xFFFF_0000);
    }

    #[test]
    fn write_blit_convert_applies_the_source_color_key() {
        let mut ctx = context();
        let src = PixelFmt {
            bpp: 1,
            rgb: false,
            r: 0,
            g: 0,
            b: 0,
            a: 0,
            palette: Some(vec![entry(255, 0, 0), entry(0, 255, 0)]),
        };
        let rows = [0u8, 1];
        let want = RECT {
            left: 0,
            top: 0,
            right: 2,
            bottom: 1,
        };
        let rect = want.clip_to_size(2, 1);
        // Index 0 is transparent; only index 1 lands.
        let key = Some(ColorKey { low: 0, high: 0 });
        assert_eq!(
            write_blit_convert(
                &mut ctx.memory,
                0x4000,
                4,
                &want,
                &rect,
                &rows,
                2,
                1,
                &src,
                &rgb565(),
                key,
                None
            ),
            DD::OK
        );
        assert_eq!(ctx.memory.read::<u16>(0x4000), 0);
        assert_eq!(ctx.memory.read::<u16>(0x4002), 0x07E0);
    }

    #[test]
    fn write_blit_convert_skips_a_paletteless_indexed_source() {
        let mut ctx = context();
        let src = PixelFmt {
            bpp: 1,
            rgb: false,
            r: 0,
            g: 0,
            b: 0,
            a: 0,
            palette: None,
        };
        let rows = [0u8, 1];
        let want = RECT {
            left: 0,
            top: 0,
            right: 2,
            bottom: 1,
        };
        let rect = want.clip_to_size(2, 1);
        assert_eq!(
            write_blit_convert(
                &mut ctx.memory,
                0x4000,
                4,
                &want,
                &rect,
                &rows,
                2,
                1,
                &src,
                &rgb565(),
                None,
                None
            ),
            DD::OK
        );
        assert_eq!(ctx.memory.read::<u32>(0x4000), 0);
    }

    #[test]
    fn palettized_expansion_falls_back_beyond_the_palette() {
        // A 2-entry palette (DDPCAPS_1BIT) indexing pixel values 0..=255:
        // indices past the table read black instead of panicking.
        let entries = vec![entry(10, 20, 30), entry(40, 50, 60)];
        let pixels = [0u8, 1, 2, 255];
        let mut buf = Vec::new();
        expand_palettized(&pixels, &entries, &mut buf);
        assert_eq!(
            buf,
            vec![
                10, 20, 30, 0, // index 0
                40, 50, 60, 0, // index 1
                0, 0, 0, 0, // index 2: out of range -> black
                0, 0, 0, 0, // index 255: out of range -> black
            ]
        );
    }

    #[test]
    fn query_interface_validates_riid_and_ppv() {
        let mut ctx = context();
        const THIS: u32 = 0x1234;
        const PPV: u32 = 0x1000;
        const RIID: u32 = 0x2000;

        // A supported ddraw7 interface writes the object pointer and returns OK.
        ctx.memory
            .write(RIID, crate::ddraw::ddraw7::IID_IDirectDraw7);
        assert_eq!(
            crate::ddraw::IDirectDraw7::QueryInterface(&mut ctx, THIS, RIID, PPV),
            DD::OK
        );
        assert_eq!(ctx.memory.try_read::<u32>(PPV), Some(THIS));

        // An unsupported interface zeros the output pointer and returns E_NOINTERFACE.
        let unknown =
            crate::ddraw::GUID::new(0xdead_beef, 0xcafe, 0xbabe, [1, 2, 3, 4, 5, 6, 7, 8]);
        ctx.memory.write(RIID + 0x20, unknown);
        ctx.memory.write::<u32>(PPV, 0x42);
        assert_eq!(
            crate::ddraw::IDirectDraw7::QueryInterface(&mut ctx, THIS, RIID + 0x20, PPV),
            DD::E_NOINTERFACE
        );
        assert_eq!(ctx.memory.try_read::<u32>(PPV), Some(0));

        // Bad riid or ppv pointers return ERR_INVALIDPARAMS instead of ignoring
        // the failure or returning E_NOINTERFACE.
        assert_eq!(
            crate::ddraw::IDirectDraw7::QueryInterface(&mut ctx, THIS, 0xffff_fff0, PPV),
            DD::ERR_INVALIDPARAMS
        );
        assert_eq!(
            crate::ddraw::IDirectDraw7::QueryInterface(&mut ctx, THIS, RIID, 0xffff_fff0),
            DD::ERR_INVALIDPARAMS
        );

        // The ddraw1 QueryInterface also validates both pointers; the
        // unsupported IID at RIID + 0x20 is refused with a null output.
        assert_eq!(
            crate::ddraw::IDirectDraw::QueryInterface(&mut ctx, THIS, RIID + 0x20, PPV),
            DD::E_NOINTERFACE
        );
        assert_eq!(ctx.memory.try_read::<u32>(PPV), Some(0));
        assert_eq!(
            crate::ddraw::IDirectDraw::QueryInterface(&mut ctx, THIS, 0xffff_fff0, PPV),
            DD::ERR_INVALIDPARAMS
        );
        assert_eq!(
            crate::ddraw::IDirectDraw::QueryInterface(&mut ctx, THIS, RIID, 0xffff_fff0),
            DD::ERR_INVALIDPARAMS
        );
    }

    #[test]
    fn surface_query_interface_addrefs() {
        // IDirectDrawSurface7::QueryInterface must AddRef the returned
        // interface pointer; otherwise a Release on the new pointer would
        // drop the object too early.
        let mut ctx = context();
        const SURF: u32 = 0x5000;
        const PPV: u32 = 0x1000;
        const RIID: u32 = 0x2000;

        let mut surface = surf16(
            DDPIXELFORMAT {
                dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
                dwFlags: 0x40,
                dwFourCC: 0,
                dwRGBBitCount: 16,
                dwRBitMask: 0xF800,
                dwGBitMask: 0x07E0,
                dwBBitMask: 0x001F,
                dwRGBAlphaBitMask: 0,
            },
            test_window(),
        );
        surface.addr = SURF;
        state()
            .surf
            .borrow_mut()
            .insert(SURF, Rc::new(RefCell::new(surface)));

        ctx.memory
            .write(RIID, crate::ddraw::IID_IDIRECTDRAWSURFACE7);
        assert_eq!(
            crate::ddraw::IDirectDrawSurface7::QueryInterface(&mut ctx, SURF, RIID, PPV),
            DD::OK
        );
        assert_eq!(ctx.memory.try_read::<u32>(PPV), Some(SURF));
        assert_eq!(state().surf.borrow()[&SURF].borrow().refs, 2);

        // An unsupported interface zeros the output pointer and leaves the
        // reference count unchanged.
        let unknown =
            crate::ddraw::GUID::new(0xdead_beef, 0xcafe, 0xbabe, [1, 2, 3, 4, 5, 6, 7, 8]);
        ctx.memory.write(RIID + 0x20, unknown);
        ctx.memory.write::<u32>(PPV, 0x42);
        assert_eq!(
            crate::ddraw::IDirectDrawSurface7::QueryInterface(&mut ctx, SURF, RIID + 0x20, PPV),
            DD::E_NOINTERFACE
        );
        assert_eq!(ctx.memory.try_read::<u32>(PPV), Some(0));
        assert_eq!(state().surf.borrow()[&SURF].borrow().refs, 2);

        // A bad output pointer is rejected before anything is written.
        assert_eq!(
            crate::ddraw::IDirectDrawSurface7::QueryInterface(&mut ctx, SURF, RIID, 0xffff_fff0),
            DD::ERR_INVALIDPARAMS
        );

        state().surf.borrow_mut().remove(&SURF);
        crate::ddraw::d3d7::bump_rast_epoch();
    }

    /// A fresh process heap for the interface-pointer allocations these
    /// tests make; returns the vtable values the `new` functions will write.
    fn ddraw_test_heap() -> (u32, u32) {
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x1000);
        }
        unsafe {
            if crate::ddraw::IDirectDraw::VTABLE == 0 {
                crate::ddraw::IDirectDraw::VTABLE = 0x1111;
            }
            if crate::ddraw::IDirectDraw7::VTABLE == 0 {
                crate::ddraw::IDirectDraw7::VTABLE = 0x2222;
            }
            (
                crate::ddraw::IDirectDraw::VTABLE,
                crate::ddraw::IDirectDraw7::VTABLE,
            )
        }
    }

    #[test]
    fn ddraw1_query_interface_upgrades_to_ddraw7() {
        // The standard DX7 upgrade path: DirectDrawCreate hands out
        // IDirectDraw and the game queries IID_IDirectDraw7 on it. The new
        // interface pointer aliases the same object and shares its ref count.
        let mut ctx = context();
        let (v1, v7) = ddraw_test_heap();
        let dd1 = {
            let mut k32 = crate::kernel32::lock();
            crate::ddraw::IDirectDraw::new(&mut ctx, &mut k32.process_heap).unwrap()
        };
        *state().ddraw.borrow_mut() = Some(DirectDraw {
            addr: dd1,
            aliases: Vec::new(),
            refs: 1,
            bytes_per_pixel: 4,
            window: None,
        });

        const RIID: u32 = 0x8000;
        const PPV: u32 = 0x9000;
        ctx.memory
            .write(RIID, crate::ddraw::ddraw7::IID_IDirectDraw7);
        assert_eq!(
            crate::ddraw::IDirectDraw::QueryInterface(&mut ctx, dd1, RIID, PPV),
            DD::OK
        );
        let dd7 = ctx.memory.try_read::<u32>(PPV).unwrap();
        assert_ne!(dd7, dd1);
        assert_eq!(ctx.memory.try_read::<u32>(dd7), Some(v7));
        let slot = state().ddraw.borrow();
        let ddraw = slot.as_ref().unwrap();
        assert_eq!(ddraw.refs, 2);
        assert_eq!(ddraw.aliases, vec![dd7]);
        drop(slot);

        // The alias names the object: methods and the ref count find it.
        assert!(state().get_ddraw(dd7).is_some());
        assert_eq!(crate::ddraw::IDirectDraw7::Release(&mut ctx, dd7), 1);
        assert_eq!(crate::ddraw::IDirectDraw::Release(&mut ctx, dd1), 0);
        assert!(state().ddraw.borrow().is_none());

        // The reverse direction works too: IID_IDirectDraw on a v7 object.
        let dd7 = {
            let mut k32 = crate::kernel32::lock();
            crate::ddraw::IDirectDraw7::new(&mut ctx, &mut k32.process_heap).unwrap()
        };
        *state().ddraw.borrow_mut() = Some(DirectDraw {
            addr: dd7,
            aliases: Vec::new(),
            refs: 1,
            bytes_per_pixel: 4,
            window: None,
        });
        ctx.memory
            .write(RIID, crate::ddraw::ddraw1::IID_IDirectDraw);
        assert_eq!(
            crate::ddraw::IDirectDraw7::QueryInterface(&mut ctx, dd7, RIID, PPV),
            DD::OK
        );
        let dd1 = ctx.memory.try_read::<u32>(PPV).unwrap();
        assert_ne!(dd1, dd7);
        assert_eq!(ctx.memory.try_read::<u32>(dd1), Some(v1));
        assert!(state().get_ddraw(dd1).is_some());
        assert_eq!(state().ddraw.borrow().as_ref().unwrap().refs, 2);

        // An unsupported IID still reports E_NOINTERFACE with a null output.
        ctx.memory.write::<u32>(PPV, 0x42);
        ctx.memory.write(
            RIID,
            crate::ddraw::GUID::new(0xdead_beef, 0xcafe, 0xbabe, [1, 2, 3, 4, 5, 6, 7, 8]),
        );
        assert_eq!(
            crate::ddraw::IDirectDraw::QueryInterface(&mut ctx, dd1, RIID, PPV),
            DD::E_NOINTERFACE
        );
        assert_eq!(ctx.memory.try_read::<u32>(PPV), Some(0));

        state().ddraw.borrow_mut().take();
    }

    #[test]
    fn ddraw_query_interface_answers_canonical_iunknown() {
        // QueryInterface(IID_IUnknown) returns the same interface pointer.
        let mut ctx = context();
        ddraw_test_heap();
        *state().ddraw.borrow_mut() = Some(DirectDraw {
            addr: 0x4321,
            aliases: Vec::new(),
            refs: 1,
            bytes_per_pixel: 4,
            window: None,
        });

        const RIID: u32 = 0x8000;
        const PPV: u32 = 0x9000;
        ctx.memory.write(RIID, crate::dplayx::IID_IUnknown);
        assert_eq!(
            crate::ddraw::IDirectDraw7::QueryInterface(&mut ctx, 0x4321, RIID, PPV),
            DD::OK
        );
        assert_eq!(ctx.memory.try_read::<u32>(PPV), Some(0x4321));
        assert_eq!(state().ddraw.borrow().as_ref().unwrap().refs, 2);

        state().ddraw.borrow_mut().take();
    }

    #[test]
    fn surface_query_interface_crosses_versions() {
        // A cross-version surface QueryInterface hands out an interface
        // pointer with the other version's vtable naming the same object;
        // the last Release on any of them drops all of its map entries.
        let mut ctx = context();
        ddraw_test_heap();
        let (sv1, sv7) = unsafe {
            if crate::ddraw::IDirectDrawSurface::VTABLE == 0 {
                crate::ddraw::IDirectDrawSurface::VTABLE = 0x3333;
            }
            if crate::ddraw::IDirectDrawSurface7::VTABLE == 0 {
                crate::ddraw::IDirectDrawSurface7::VTABLE = 0x4444;
            }
            (
                crate::ddraw::IDirectDrawSurface::VTABLE,
                crate::ddraw::IDirectDrawSurface7::VTABLE,
            )
        };
        let surf7 = {
            let mut k32 = crate::kernel32::lock();
            crate::ddraw::IDirectDrawSurface7::new(&mut ctx, &mut k32.process_heap).unwrap()
        };
        let mut surface = surf16(
            DDPIXELFORMAT {
                dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
                dwFlags: 0x40,
                dwFourCC: 0,
                dwRGBBitCount: 16,
                dwRBitMask: 0xF800,
                dwGBitMask: 0x07E0,
                dwBBitMask: 0x001F,
                dwRGBAlphaBitMask: 0,
            },
            test_window(),
        );
        surface.addr = surf7;
        state()
            .surf
            .borrow_mut()
            .insert(surf7, Rc::new(RefCell::new(surface)));

        const RIID: u32 = 0x8000;
        const PPV: u32 = 0x9000;

        // IID_IDirectDrawSurface on a v7 surface hands out a v1 pointer.
        ctx.memory
            .write(RIID, crate::ddraw::ddraw1::IID_IDirectDrawSurface);
        assert_eq!(
            crate::ddraw::IDirectDrawSurface7::QueryInterface(&mut ctx, surf7, RIID, PPV),
            DD::OK
        );
        let surf1 = ctx.memory.try_read::<u32>(PPV).unwrap();
        assert_ne!(surf1, surf7);
        assert_eq!(ctx.memory.try_read::<u32>(surf1), Some(sv1));
        {
            let surfaces = state().surf.borrow();
            assert!(Rc::ptr_eq(&surfaces[&surf7], &surfaces[&surf1]));
            assert_eq!(surfaces[&surf7].borrow().refs, 2);
        }

        // IID_IDirectDrawSurface7 on the v1 pointer hands out another v7
        // pointer to the same object.
        ctx.memory
            .write(RIID, crate::ddraw::IID_IDIRECTDRAWSURFACE7);
        assert_eq!(
            crate::ddraw::IDirectDrawSurface::QueryInterface(&mut ctx, surf1, RIID, PPV),
            DD::OK
        );
        let surf7b = ctx.memory.try_read::<u32>(PPV).unwrap();
        assert_eq!(ctx.memory.try_read::<u32>(surf7b), Some(sv7));
        assert_eq!(state().surf.borrow()[&surf7].borrow().refs, 3);

        // Releases on any interface count the shared object; the last one
        // drops every interface-pointer entry naming it.
        assert_eq!(
            crate::ddraw::IDirectDrawSurface7::Release(&mut ctx, surf7b),
            2
        );
        assert_eq!(
            crate::ddraw::IDirectDrawSurface::Release(&mut ctx, surf7),
            1
        );
        assert_eq!(
            crate::ddraw::IDirectDrawSurface::Release(&mut ctx, surf1),
            0
        );
        let surfaces = state().surf.borrow();
        assert!(!surfaces.contains_key(&surf7));
        assert!(!surfaces.contains_key(&surf1));
        assert!(!surfaces.contains_key(&surf7b));
        drop(surfaces);
        // The interface-pointer blocks are freed along with the object.
        let k32 = crate::kernel32::lock();
        assert!(k32.process_heap.block_size(surf7).is_none());
        assert!(k32.process_heap.block_size(surf1).is_none());
        assert!(k32.process_heap.block_size(surf7b).is_none());
    }

    #[test]
    fn palette_lifetime_addref_release_and_attachment() {
        // A palette tracks real references: QueryInterface, AddRef,
        // GetPalette, and a surface attachment each hold one, and the object
        // is freed only when the last of them is released.
        let mut ctx = context();
        ddraw_test_heap();
        unsafe {
            if crate::ddraw::IDirectDrawPalette::VTABLE == 0 {
                crate::ddraw::IDirectDrawPalette::VTABLE = 0x5555;
            }
        }
        let pal = {
            let mut k32 = crate::kernel32::lock();
            crate::ddraw::IDirectDrawPalette::new(&mut ctx, &mut k32.process_heap).unwrap()
        };
        state().palette.borrow_mut().insert(
            pal,
            Rc::new(RefCell::new(Palette {
                entries: vec![],
                refs: 1,
            })),
        );

        const SURF: u32 = 0x6000;
        const RIID: u32 = 0x8000;
        const PPV: u32 = 0x9000;
        let mut surface = surf16(DDPIXELFORMAT::default(), test_window());
        surface.addr = SURF;
        state()
            .surf
            .borrow_mut()
            .insert(SURF, Rc::new(RefCell::new(surface)));

        // SetPalette attaches the palette and holds a reference on it.
        assert_eq!(
            crate::ddraw::IDirectDrawSurface7::SetPalette(&mut ctx, SURF, pal),
            DD::OK
        );
        assert_eq!(state().palette.borrow()[&pal].borrow().refs, 2);

        // Releasing the app's own pointer leaves the attachment's reference.
        assert_eq!(crate::ddraw::IDirectDrawPalette::Release(&mut ctx, pal), 1);
        assert!(state().palette.borrow().contains_key(&pal));

        // GetPalette returns the interface pointer and AddRefs it.
        assert_eq!(
            crate::ddraw::IDirectDrawSurface7::GetPalette(&mut ctx, SURF, PPV),
            DD::OK
        );
        assert_eq!(ctx.memory.try_read::<u32>(PPV), Some(pal));
        assert_eq!(state().palette.borrow()[&pal].borrow().refs, 2);

        // QueryInterface on the palette's own IID returns `this` +AddRef.
        ctx.memory
            .write(RIID, crate::ddraw::ddraw1::IID_IDirectDrawPalette);
        assert_eq!(
            crate::ddraw::IDirectDrawPalette::QueryInterface(&mut ctx, pal, RIID, PPV),
            DD::OK
        );
        assert_eq!(ctx.memory.try_read::<u32>(PPV), Some(pal));
        assert_eq!(state().palette.borrow()[&pal].borrow().refs, 3);
        assert_eq!(crate::ddraw::IDirectDrawPalette::AddRef(&mut ctx, pal), 4);

        // Releasing the surface drops the attachment's reference.
        assert_eq!(
            crate::ddraw::IDirectDrawSurface7::Release(&mut ctx, SURF),
            0
        );
        assert_eq!(state().palette.borrow()[&pal].borrow().refs, 3);

        // The last release frees the object and its interface block.
        assert_eq!(crate::ddraw::IDirectDrawPalette::Release(&mut ctx, pal), 2);
        assert_eq!(crate::ddraw::IDirectDrawPalette::Release(&mut ctx, pal), 1);
        assert_eq!(crate::ddraw::IDirectDrawPalette::Release(&mut ctx, pal), 0);
        assert!(!state().palette.borrow().contains_key(&pal));
    }

    #[test]
    fn live_surfaces_dedupes_interface_aliases() {
        // A surface object reachable through several interface pointers is
        // enumerated once — map keys are per-pointer, objects are shared.
        let before = live_surfaces().len();
        let surface = Rc::new(RefCell::new(surf16(
            DDPIXELFORMAT::default(),
            test_window(),
        )));
        state().surf.borrow_mut().insert(0x5000, surface.clone());
        state().surf.borrow_mut().insert(0x6000, surface);
        state().surf.borrow_mut().insert(
            0x7000,
            Rc::new(RefCell::new(surf16(
                DDPIXELFORMAT::default(),
                test_window(),
            ))),
        );
        assert_eq!(live_surfaces().len(), before + 2);
        for key in [0x5000, 0x6000, 0x7000] {
            state().surf.borrow_mut().remove(&key);
        }
        crate::ddraw::d3d7::bump_rast_epoch();
    }

    #[test]
    fn alloc_wstring_writes_nul_terminated_utf16() {
        // The *W enumeration callbacks receive LPWSTRs: little-endian
        // u16 units ending in a double nul.
        let mut ctx = context();
        ddraw_test_heap();
        let addr = alloc_wstring(&mut ctx, "DISPLAY").unwrap();
        let units: Vec<u16> = (0..8)
            .map(|i| ctx.memory.try_read::<u16>(addr + i * 2).unwrap())
            .collect();
        assert_eq!(String::from_utf16(&units[..7]).unwrap(), "DISPLAY");
        assert_eq!(units[7], 0);
    }

    #[test]
    fn alloc_zeroed_guid_writes_a_null_guid() {
        // Enumerate-ex callbacks get a pointer to a zeroed GUID for the
        // primary display driver.
        let mut ctx = context();
        ddraw_test_heap();
        let addr = alloc_zeroed_guid(&mut ctx).unwrap();
        assert_eq!(
            crate::Ptr::<GUID>::new(addr).read(&ctx.memory),
            Some(GUID::default())
        );
    }
}
