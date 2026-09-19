//! Direct3D 7 interfaces hung off `IDirectDraw7::QueryInterface`.
//!
//! The device tracks all the state the API can express (transforms,
//! viewports, materials, lights, render states, texture bindings, clip
//! state) so Get/Set pairs round-trip correctly. On top of that a software
//! rasterizer draws the pre-transformed, pre-lit `D3DFVF_XYZRHW` triangle
//! primitives the game submits, writing 16-bit color and depth straight
//! into the render-target and z-buffer surfaces; other FVF layouts and
//! primitive types are acknowledged without producing pixels.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{
    AtomicBool, AtomicPtr, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering,
};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock};

use runtime::*;

use super::types::{DD, DDPIXELFORMAT, DDSCAPS};
use crate::{
    RECT,
    ddraw::{GUID, state},
    heap::Heap,
    kernel32,
};

/// Debug env knobs read once. `env::var` allocates and scans environ, so
/// the per-draw and per-segment sites below cannot afford to call it.
pub(crate) struct EnvKnobs {
    no_clear_skip: bool,
    tex_dump: Option<String>,
    no_yflip: bool,
    probe: Option<(i32, i32, i32, i32)>,
    no_ztest: bool,
    line_debug: bool,
    /// THESEUS_NO_STREAM=1 falls back to drain-at-flush batching.
    no_stream: bool,
    /// THESEUS_NO_DEFER=1 presents synchronously at every Flip — the
    /// default defers by a frame through a queued stage copy so the
    /// guest thread never waits on the drain.
    no_defer: bool,
    /// THESEUS_FLUSH_PROF=1 enables the per-claim wall-clock timing that
    /// fills `band_ns`; the clock reads are skipped otherwise.
    flush_prof: bool,
    /// THESEUS_NEON_DIAG=1 logs each distinct draw-state combination that
    /// misses the NEON fast-path gate, once.
    neon_diag: bool,
    /// Scanline-band workers for the deferred raster queue; <= 1 renders
    /// every draw inline exactly as before.
    pub(crate) par_threads: usize,
    /// THESEUS_NO_PRODUCER=1 expands draws on the emulation thread instead
    /// of the producer thread (submit stays deferred either way).
    no_producer: bool,
    /// THESEUS_NO_STEAL=1 restores the pure-yield backpressure wait — the
    /// emulation thread no longer expands queued jobs while stalled.
    no_steal: bool,
    /// THESEUS_SRC_DUMP=<path>/_AT=<n> dump the nth 640x480 blit source.
    pub(crate) src_dump: Option<String>,
    pub(crate) src_dump_at: u64,
    /// THESEUS_FLUSH_STATS=1 accumulates per-flush (calls, backlog, ns)
    /// tables; cached so the per-flush check is a bool read.
    pub(crate) flush_stats: bool,
}

/// Bumped by every mutation a draw snapshot can observe: device render
/// state, texture-stage state, texture bindings, transforms, viewport,
/// material, lights, render target — and on the surface side, map
/// insert/remove, attachment changes, and a surface's first pixel
/// allocation (the mip chain walks `pixels`). `rasterize` reuses the
/// device's cached `RastTargets` while the epoch is unchanged.
pub(crate) static RAST_EPOCH: AtomicU64 = AtomicU64::new(0);

pub(crate) fn bump_rast_epoch() {
    RAST_EPOCH.fetch_add(1, Ordering::Relaxed);
}

pub(crate) static ENV_KNOBS: LazyLock<EnvKnobs> = LazyLock::new(|| EnvKnobs {
    no_clear_skip: std::env::var("THESEUS_NO_CLEAR_SKIP").is_ok(),
    tex_dump: std::env::var("THESEUS_TEX_DUMP").ok(),
    no_yflip: std::env::var("THESEUS_NO_YFLIP").is_ok(),
    probe: std::env::var("THESEUS_PROBE").ok().and_then(|s| {
        let mut f = s.split(',').map(|p| p.parse::<i32>().ok());
        Some((
            f.next()??,
            f.next()??,
            f.next().flatten().unwrap_or(0),
            f.next().flatten().unwrap_or(0),
        ))
    }),
    no_ztest: std::env::var("THESEUS_NO_ZTEST").is_ok(),
    no_stream: std::env::var("THESEUS_NO_STREAM").is_ok(),
    no_defer: std::env::var("THESEUS_NO_DEFER").is_ok(),
    no_producer: std::env::var("THESEUS_NO_PRODUCER").is_ok(),
    no_steal: std::env::var("THESEUS_NO_STEAL").is_ok(),
    flush_prof: std::env::var("THESEUS_FLUSH_PROF").is_ok(),
    neon_diag: std::env::var("THESEUS_NEON_DIAG").is_ok(),
    line_debug: std::env::var("THESEUS_LINE_DEBUG").is_ok(),
    par_threads: std::env::var("THESEUS_PAR_RASTER")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .min(6)
        }),
    src_dump: std::env::var("THESEUS_SRC_DUMP").ok(),
    src_dump_at: std::env::var("THESEUS_SRC_DUMP_AT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0),
    flush_stats: std::env::var("THESEUS_FLUSH_STATS").is_ok(),
});

fn log_vertex_start(ctx: &mut Context, v: u32, vcount: u32, fvf: u32) {
    if !log::log_enabled!(log::Level::Debug) || v == 0 || vcount == 0 || fvf == 0 {
        return;
    }
    let size = vertex_size(fvf);
    let max = (size * vcount.min(2)).min(64) as usize;
    let max = max.min(ctx.memory.bytes.len().saturating_sub(v as usize));
    let mut bytes = Vec::with_capacity(max);
    for i in 0..max as u32 {
        bytes.push(ctx.memory.read::<u8>(v + i));
    }
    log::debug!("  vertex data: {:02x?}", bytes);
}

pub const IID_IDirect3D7: GUID = GUID::new(
    0xf5049e77,
    0x4861,
    0x11d2,
    [0xa4, 0x07, 0x00, 0xa0, 0xc9, 0x06, 0x29, 0xa8],
);
const IID_IDIRECT3DVERTEXBUFFER7: GUID = GUID::new(
    0xf5049e7d,
    0x4861,
    0x11d2,
    [0xa4, 0x07, 0x00, 0xa0, 0xc9, 0x06, 0x29, 0xa8],
);
const IID_IDIRECT3DDEVICE7: GUID = GUID::new(
    0xf5049e7e,
    0x4861,
    0x11d2,
    [0xa4, 0x07, 0x00, 0xa0, 0xc9, 0x06, 0x29, 0xa8],
);

// The device GUIDs a Direct3D 7 driver of this era enumerates.
const IID_IDIRECT3DTNLHALDEVICE: GUID = GUID::new(
    0xf5049e78,
    0x4861,
    0x11d2,
    [0xa4, 0x07, 0x00, 0xa0, 0xc9, 0x06, 0x29, 0xa8],
);
const IID_IDIRECT3DHALDEVICE: GUID = GUID::new(
    0x84e63de0,
    0x46aa,
    0x11cf,
    [0x81, 0x6f, 0x00, 0x00, 0xc0, 0x20, 0x15, 0x6e],
);
const IID_IDIRECT3DRGBDEVICE: GUID = GUID::new(
    0xa4665c60,
    0xa267,
    0x11cf,
    [0x81, 0x6f, 0x00, 0x00, 0xc0, 0x20, 0x15, 0x6e],
);

const IID_IUNKNOWN: GUID = GUID::new(0, 0, 0, [0; 8]);

#[repr(C)]
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    zerocopy::FromBytes,
    zerocopy::IntoBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
)]
pub struct D3DPRIMCAPS {
    pub dwSize: u32,
    pub dwMiscCaps: u32,
    pub dwRasterCaps: u32,
    pub dwZCmpCaps: u32,
    pub dwSrcBlendCaps: u32,
    pub dwDestBlendCaps: u32,
    pub dwAlphaCmpCaps: u32,
    pub dwShadeCaps: u32,
    pub dwTextureCaps: u32,
    pub dwTextureFilterCaps: u32,
    pub dwTextureBlendCaps: u32,
    pub dwTextureAddressCaps: u32,
    pub dwStippleWidth: u32,
    pub dwStippleHeight: u32,
}

#[repr(C)]
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    zerocopy::FromBytes,
    zerocopy::IntoBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
)]
pub struct D3DDEVICEDESC7 {
    pub dwDevCaps: u32,
    pub dpcLineCaps: D3DPRIMCAPS,
    pub dpcTriCaps: D3DPRIMCAPS,
    pub dwDeviceRenderBitDepth: u32,
    pub dwDeviceZBufferBitDepth: u32,
    pub dwMinTextureWidth: u32,
    pub dwMinTextureHeight: u32,
    pub dwMaxTextureWidth: u32,
    pub dwMaxTextureHeight: u32,
    pub dwMaxTextureRepeat: u32,
    pub dwMaxTextureAspectRatio: u32,
    pub dwMaxAnisotropy: u32,
    pub dvGuardBandLeft: f32,
    pub dvGuardBandRight: f32,
    pub dvGuardBandTop: f32,
    pub dvGuardBandBottom: f32,
    pub dvExtentsAdjust: f32,
    pub dwStencilCaps: u32,
    pub dwFVFCaps: u32,
    pub dwTextureOpCaps: u32,
    pub wMaxTextureBlendStages: u16,
    pub wMaxSimultaneousTextures: u16,
    pub dwMaxActiveLights: u32,
    pub dvMaxVertexW: f32,
    pub deviceGUID: GUID,
    pub wMaxUserClipPlanes: u16,
    pub wMaxVertexBlendMatrices: u16,
    pub dwVertexProcessingCaps: u32,
    pub dwReserved1: u32,
    pub dwReserved2: u32,
    pub dwReserved3: u32,
    pub dwReserved4: u32,
}

#[repr(C)]
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    zerocopy::FromBytes,
    zerocopy::IntoBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
)]
pub struct D3DVERTEXBUFFERDESC {
    pub dwSize: u32,
    pub dwCaps: u32,
    pub dwFVF: u32,
    pub dwNumVertices: u32,
}

#[repr(C)]
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    zerocopy::FromBytes,
    zerocopy::IntoBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
)]
pub struct D3DVIEWPORT7 {
    pub dwX: u32,
    pub dwY: u32,
    pub dwWidth: u32,
    pub dwHeight: u32,
    pub dvMinZ: f32,
    pub dvMaxZ: f32,
}

#[repr(C)]
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    zerocopy::FromBytes,
    zerocopy::IntoBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
    PartialEq,
)]
pub struct D3DMATERIAL7 {
    pub diffuse: [f32; 4],
    pub ambient: [f32; 4],
    pub specular: [f32; 4],
    pub emissive: [f32; 4],
    pub power: f32,
}

#[repr(C)]
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    zerocopy::FromBytes,
    zerocopy::IntoBytes,
    zerocopy::Immutable,
    zerocopy::KnownLayout,
)]
pub struct D3DCLIPSTATUS {
    pub dwFlags: u32,
    pub dwStatus: u32,
    pub minx: f32,
    pub maxx: f32,
    pub miny: f32,
    pub maxy: f32,
    pub minz: f32,
    pub maxz: f32,
}

/// sizeof(D3DLIGHT7); the contents are opaque to the no-rasterizer model.
const D3DLIGHT7_SIZE: usize = 104;

/// A high-end-for-2000 device description, matching the generous capability
/// reporting the DirectDraw `GetCaps` path already uses.
fn device_desc7(guid: GUID) -> D3DDEVICEDESC7 {
    let prim = D3DPRIMCAPS {
        dwSize: std::mem::size_of::<D3DPRIMCAPS>() as u32,
        dwMiscCaps: 0x003F_CFFF,
        dwRasterCaps: 0x0F7F_F1F1,
        dwZCmpCaps: 0xFF,
        dwSrcBlendCaps: 0x3FFF,
        dwDestBlendCaps: 0x3FFF,
        dwAlphaCmpCaps: 0xFF,
        dwShadeCaps: 0x000F_0FCF,
        dwTextureCaps: 0x03FD_3F77,
        dwTextureFilterCaps: 0x0707_FFFF,
        dwTextureBlendCaps: 0xFF,
        dwTextureAddressCaps: 0x3F,
        dwStippleWidth: 32,
        dwStippleHeight: 32,
    };
    D3DDEVICEDESC7 {
        dwDevCaps: 0x001F_DFFF,
        dpcLineCaps: prim,
        dpcTriCaps: prim,
        dwDeviceRenderBitDepth: 0x200 | 0x800, // DDBD_16 | DDBD_32
        dwDeviceZBufferBitDepth: 0x200 | 0x400 | 0x800,
        dwMinTextureWidth: 1,
        dwMinTextureHeight: 1,
        dwMaxTextureWidth: 2048,
        dwMaxTextureHeight: 2048,
        dwMaxTextureRepeat: 2048,
        dwMaxTextureAspectRatio: 2048,
        dwMaxAnisotropy: 2,
        dvGuardBandLeft: 0.0,
        dvGuardBandRight: 0.0,
        dvGuardBandTop: 0.0,
        dvGuardBandBottom: 0.0,
        dvExtentsAdjust: 0.0,
        dwStencilCaps: 0xFF,
        dwFVFCaps: 0x0008_0008, // DONOTSTRIPELEMENTS | 8 texture coord sets
        dwTextureOpCaps: 0x03FF_FFFC,
        wMaxTextureBlendStages: 8,
        wMaxSimultaneousTextures: 4,
        dwMaxActiveLights: u32::MAX,
        dvMaxVertexW: 1.0e10,
        deviceGUID: guid,
        wMaxUserClipPlanes: 6,
        wMaxVertexBlendMatrices: 4,
        dwVertexProcessingCaps: 0xFF,
        dwReserved1: 0,
        dwReserved2: 0,
        dwReserved3: 0,
        dwReserved4: 0,
    }
}

/// Texture pixel formats the emulated device enumerates, most common first.
fn texture_formats() -> Vec<DDPIXELFORMAT> {
    let rgb = |count: u32, r: u32, g: u32, b: u32, a: u32, extra: u32| DDPIXELFORMAT {
        dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
        dwFlags: 0x40 | extra, // DDPF_RGB
        dwFourCC: 0,
        dwRGBBitCount: count,
        dwRBitMask: r,
        dwGBitMask: g,
        dwBBitMask: b,
        dwRGBAlphaBitMask: a,
    };
    vec![
        rgb(16, 0xF800, 0x07E0, 0x001F, 0, 0),      // R5G6B5
        rgb(16, 0x7C00, 0x03E0, 0x001F, 0, 0),      // X1R5G5B5
        rgb(16, 0x0F00, 0x00F0, 0x000F, 0xF000, 0), // A4R4G4B4
        rgb(16, 0x7C00, 0x03E0, 0x001F, 0x8000, 0), // A1R5G5B5
        // 32-bit surfaces store RGBA bytes, so R is the low byte here.
        rgb(32, 0x00FF, 0xFF00, 0xFF0000, 0xFF000000, 0), // A8R8G8B8
        rgb(32, 0x00FF, 0xFF00, 0xFF0000, 0, 0),          // X8R8G8B8
        rgb(8, 0, 0, 0, 0, 0x20),                         // palettized
    ]
}

fn zbuffer_formats() -> Vec<DDPIXELFORMAT> {
    // For depth formats the unions read as dwZBufferBitDepth, then
    // dwStencilBitDepth, dwZBitMask, dwStencilBitMask.
    let z = |depth: u32, stencil: u32, zmask: u32, smask: u32| DDPIXELFORMAT {
        dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
        dwFlags: 0x400, // DDPF_ZBUFFER
        dwFourCC: 0,
        dwRGBBitCount: depth,
        dwRBitMask: stencil,
        dwGBitMask: zmask,
        dwBBitMask: smask,
        dwRGBAlphaBitMask: 0,
    };
    vec![
        z(16, 0, 0x0000_FFFF, 0),
        z(32, 0, 0xFFFF_FFFF, 0),
        z(32, 8, 0xFFFF_FF00, 0x0000_00FF), // D24S8
    ]
}

/// Byte stride of a flexible-vertex-format vertex.
fn vertex_size(fvf: u32) -> u32 {
    let mut size = match fvf & 0x400E {
        0x002 => 12,                                       // D3DFVF_XYZ
        0x004 => 16,                                       // D3DFVF_XYZRHW
        0x4002 => 16,                                      // D3DFVF_XYZW
        n @ (0x006..=0x00e) => 16 + ((n - 0x006) / 2) * 4, // D3DFVF_XYZB1..5
        _ => 12,
    };
    if fvf & 0x1000 != 0 || fvf & 0x8000 != 0 {
        size += 4; // D3DFVF_LASTBETA_UBYTE4 / LASTBETA_D3DCOLOR
    }
    if fvf & 0x010 != 0 {
        size += 4 * 3; // D3DFVF_NORMAL
    }
    if fvf & 0x020 != 0 {
        size += 4; // D3DFVF_PSIZE
    }
    if fvf & 0x040 != 0 {
        size += 4; // D3DFVF_DIFFUSE
    }
    if fvf & 0x080 != 0 {
        size += 4; // D3DFVF_SPECULAR
    }
    for i in 0..((fvf & 0x0F00) >> 8) {
        // D3DFVF_TEXCOORDSIZE fields are two bits each starting at bit 16;
        // the encoded value maps to {2, 3, 4, 1} floats.
        let floats = [2, 3, 4, 1][((fvf >> (16 + i * 2)) & 3) as usize];
        size += floats * 4;
    }
    size
}

/// D3D state maps are keyed by small integer ids and read several times
/// per draw call, so SipHash's ~15ns/lookup shows up in profiles. A
/// multiply-mix is enough at these cardinalities.
#[derive(Default)]
pub struct KeyHasher(u64);

impl std::hash::Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        let h = self.0;
        h ^ (h >> 32)
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ b as u64).wrapping_mul(0x9E3779B97F4A7C15);
        }
    }
    fn write_u32(&mut self, i: u32) {
        self.0 = (self.0 ^ i as u64).wrapping_mul(0x9E3779B97F4A7C15);
    }
    fn write_usize(&mut self, i: usize) {
        self.write_u32(i as u32);
    }
}

pub type SmallMap<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<KeyHasher>>;

pub struct Device {
    pub addr: u32,
    pub refs: u32,
    pub d3d: u32,
    pub render_target: u32,
    pub(crate) transforms: SmallMap<u32, [f32; 16]>,
    viewport: Option<D3DVIEWPORT7>,
    material: Option<D3DMATERIAL7>,
    lights: SmallMap<u32, [u8; D3DLIGHT7_SIZE]>,
    lights_enabled: SmallMap<u32, bool>,
    /// Render states are small enum ids; direct-indexed reads replace the
    /// ~15 map lookups the submit path ran per draw. Ids past the array
    /// land in the overflow map so arbitrary driver-private ids keep
    /// working.
    render_states: [u32; Self::RS_LEN],
    render_states_hi: SmallMap<u32, u32>,
    /// `(stage, state)` pairs flat-indexed; `u32::MAX` marks unset so a
    /// written zero stays distinguishable. Out-of-range pairs go to the
    /// overflow map (and MAX-valued writes must too, or the sentinel
    /// would swallow them).
    texture_stage_states: [[u32; Self::TSS_STATE_LEN]; Self::TSS_STAGE_LEN],
    texture_stage_states_hi: SmallMap<(u32, u32), u32>,
    textures: [u32; Self::TEX_STAGE_LEN],
    textures_hi: SmallMap<u32, u32>,
    clip_status: Option<D3DCLIPSTATUS>,
    clip_planes: SmallMap<u32, [f32; 4]>,
    in_scene: bool,
    /// Geometry submitted since the last color clear — the mid-scene
    /// Clear heuristic. Marked on the emulation thread at draw-call
    /// time, so `Clear` reads it without waiting on the producer.
    drew: bool,
    /// Draw snapshots keyed by (bound stage-0 texture, render target),
    /// each valid while `RAST_EPOCH` is unchanged — every render-state,
    /// texture-stage, transform, viewport, material, light, and
    /// surface-structure mutation bumps the epoch. Texture and
    /// render-target rebinds move the key instead of invalidating, so
    /// alternating binds still hit. Bounded — a flood of distinct
    /// bindings clears it rather than growing.
    targets_cache: SmallMap<(u32, u32), (u64, Arc<RastTargets>)>,
}

impl Device {
    /// D3D7 render-state ids fit in a byte; D3DTSS has 8 stages with
    /// state ids under 64 (TEXTURETRANSFORMFLAGS = 24 is the highest MM2
    /// uses). Larger ids degrade to the overflow maps.
    const RS_LEN: usize = 256;
    const TSS_STAGE_LEN: usize = 8;
    const TSS_STATE_LEN: usize = 64;
    const TEX_STAGE_LEN: usize = 8;
    /// Unset marker for the flat texture-stage table.
    const TSS_UNSET: u32 = u32::MAX;

    fn new(addr: u32, d3d: u32, render_target: u32) -> Self {
        Device {
            addr,
            refs: 1,
            d3d,
            render_target,
            transforms: SmallMap::default(),
            viewport: None,
            material: None,
            lights: SmallMap::default(),
            lights_enabled: SmallMap::default(),
            render_states: std::array::from_fn(|i| default_render_state(i as u32)),
            render_states_hi: SmallMap::default(),
            texture_stage_states: [[Self::TSS_UNSET; Self::TSS_STATE_LEN]; Self::TSS_STAGE_LEN],
            texture_stage_states_hi: SmallMap::default(),
            textures: [0; Self::TEX_STAGE_LEN],
            textures_hi: SmallMap::default(),
            clip_status: None,
            clip_planes: SmallMap::default(),
            in_scene: false,
            drew: false,
            targets_cache: SmallMap::default(),
        }
    }

    #[inline]
    fn render_state(&self, s: u32) -> u32 {
        if (s as usize) < Self::RS_LEN {
            self.render_states[s as usize]
        } else {
            self.render_states_hi
                .get(&s)
                .copied()
                .unwrap_or_else(|| default_render_state(s))
        }
    }

    #[inline]
    fn set_render_state(&mut self, s: u32, v: u32) {
        // Only a real change invalidates draw snapshots — MM2 rewrites the
        // same states every draw, and an unconditional bump would rebuild
        // every RastTargets cache entry between them.
        let cur = self.render_state(s);
        if cur == v {
            return;
        }
        bump_rast_epoch();
        if (s as usize) < Self::RS_LEN {
            self.render_states[s as usize] = v;
        } else {
            self.render_states_hi.insert(s, v);
        }
    }

    /// The raw stored texture-stage state, `None` when unset.
    #[inline]
    fn tss(&self, stage: u32, s: u32) -> Option<u32> {
        if (stage as usize) < Self::TSS_STAGE_LEN && (s as usize) < Self::TSS_STATE_LEN {
            let v = self.texture_stage_states[stage as usize][s as usize];
            if v == Self::TSS_UNSET {
                self.texture_stage_states_hi.get(&(stage, s)).copied()
            } else {
                Some(v)
            }
        } else {
            self.texture_stage_states_hi.get(&(stage, s)).copied()
        }
    }

    #[inline]
    fn set_tss(&mut self, stage: u32, s: u32, v: u32) {
        // Same change-gating as set_render_state: an identical write keeps
        // the draw-snapshot cache warm.
        if self.tss(stage, s) == Some(v) {
            return;
        }
        bump_rast_epoch();
        if (stage as usize) < Self::TSS_STAGE_LEN && (s as usize) < Self::TSS_STATE_LEN {
            // A MAX-valued write would alias the unset sentinel, so it is
            // recorded in the overflow map too; reads consult the map only
            // when the slot shows MAX, so a later real write wins anyway.
            self.texture_stage_states[stage as usize][s as usize] = v;
            if v == Self::TSS_UNSET {
                self.texture_stage_states_hi.insert((stage, s), v);
            }
        } else {
            self.texture_stage_states_hi.insert((stage, s), v);
        }
    }

    #[inline]
    fn texture(&self, stage: u32) -> u32 {
        if (stage as usize) < Self::TEX_STAGE_LEN {
            self.textures[stage as usize]
        } else {
            self.textures_hi.get(&stage).copied().unwrap_or(0)
        }
    }

    /// Returns the texture the stage held before the call. No epoch bump:
    /// the bound handle is part of the draw-snapshot cache key, so a
    /// rebind just selects a different entry.
    #[inline]
    fn set_texture(&mut self, stage: u32, tex: u32) -> u32 {
        if (stage as usize) < Self::TEX_STAGE_LEN {
            std::mem::replace(&mut self.textures[stage as usize], tex)
        } else if tex == 0 {
            self.textures_hi.remove(&stage).unwrap_or(0)
        } else {
            self.textures_hi.insert(stage, tex).unwrap_or(0)
        }
    }

    /// Every bound texture address, for the Release ref drop.
    fn bound_textures(&self) -> Vec<u32> {
        self.textures
            .iter()
            .copied()
            .filter(|&t| t != 0)
            .chain(self.textures_hi.values().copied())
            .collect()
    }
}

pub struct VertexBuffer {
    pub addr: u32,
    pub refs: u32,
    pub desc: D3DVERTEXBUFFERDESC,
    pub data: u32,
    pub data_len: u32,
}

#[derive(Default)]
pub struct D3DState {
    /// IDirect3D7 top-level objects, tracked so AddRef/Release can manage
    /// their lifetime instead of returning constant stub values.
    pub d3d7_objects: RefCell<SmallMap<u32, u32>>,
    pub devices: RefCell<SmallMap<u32, Device>>,
    pub vertex_buffers: RefCell<SmallMap<u32, VertexBuffer>>,
    /// Texture surface addresses already reported as never-written, so the
    /// rasterizer diagnostic logs each one only once.
    unwritten_textures: RefCell<std::collections::HashSet<u32>>,
    /// Texture surface addresses already dumped via THESEUS_TEX_DUMP.
    dumped_textures: RefCell<std::collections::HashSet<u32>>,
    /// Texture surfaces already reported for unrecognized pixel masks.
    odd_textures: RefCell<std::collections::HashSet<u32>>,
    /// Texture stages (other than 0) already reported as unsampled.
    seen_stages: RefCell<std::collections::HashSet<u32>>,
    state_blocks: RefCell<std::collections::HashSet<u32>>,
    next_state_block: std::cell::Cell<u32>,
    /// Unique render-target and texture pixel spans of the draws in the
    /// raster queue, kept deduplicated so the render-to-texture overlap
    /// check at enqueue is O(unique spans) with no allocation instead of
    /// O(queued draws) with two Vec builds each. Cleared with the queue.
    /// Mutex because the producer thread registers spans while the
    /// emulation thread clears them at drain.
    raster_rt_spans: Mutex<Vec<std::ops::Range<u32>>>,
    /// (span, unordered) — unordered readers can't rely on residue-class
    /// order against writers, so a queued write to their span must flush.
    raster_tex_spans: Mutex<Vec<(std::ops::Range<u32>, bool)>>,
}

impl D3DState {
    fn alloc_state_block(&self) -> u32 {
        let id = self.next_state_block.get().max(1);
        self.next_state_block.set(id + 1);
        self.state_blocks.borrow_mut().insert(id);
        id
    }
}

// OnceLock rather than cell::OnceCell: winapi helpers can run on host
// threads (winmm timer/wave callbacks), and cell::OnceCell::get_or_init
// panics with "reentrant init" when two threads race the initializer.
struct StaticState(OnceLock<D3DState>);
unsafe impl Sync for StaticState {}
static D3D_STATE: StaticState = StaticState(OnceLock::new());

pub fn d3d_state() -> &'static D3DState {
    D3D_STATE.0.get_or_init(D3DState::default)
}

fn read_matrix(memory: &Memory, addr: u32) -> [f32; 16] {
    memory.read::<[f32; 16]>(addr)
}

fn write_matrix(memory: &mut Memory, addr: u32, m: [f32; 16]) {
    memory.write::<[f32; 16]>(addr, m);
}

/// The D3D6 `D3DTRANSFORMSTATE_WORLD` (1) and the D3D7
/// `D3DTS_WORLDMATRIX(0)` (256) name the same world transform — a binary
/// compiled against either header programs its world matrix under one of
/// the two ids, and MM2 uses 1. Normalize to the canonical D3D7 slot so
/// both encodings read and write one entry instead of composing as two
/// independent transforms.
fn transform_slot(dwState: u32) -> u32 {
    if dwState == 1 { 256 } else { dwState }
}

fn mat_mul(a: [f32; 16], b: [f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for row in 0..4 {
        for col in 0..4 {
            // Same left-associated sum as a (0..4).map().sum() fold —
            // written out so the compiler sees plain fmas instead of
            // an iterator fold.
            out[row * 4 + col] = 0.0
                + a[row * 4] * b[col]
                + a[row * 4 + 1] * b[4 + col]
                + a[row * 4 + 2] * b[8 + col]
                + a[row * 4 + 3] * b[12 + col];
        }
    }
    out
}

pub mod IDirect3D7 {
    use super::*;

    pub const VTABLE_ENTRIES: [&str; 8] = [
        "QueryInterface",
        "AddRef",
        "Release",
        "EnumDevices",
        "CreateDevice",
        "CreateVertexBuffer",
        "EnumZBufferFormats",
        "EvictManagedTextures",
    ];

    pub const VTABLE_FUNCS: [runtime::ContFn; 8] = [
        QueryInterface_stdcall,
        AddRef_stdcall,
        Release_stdcall,
        EnumDevices_stdcall,
        CreateDevice_stdcall,
        CreateVertexBuffer_stdcall,
        EnumZBufferFormats_stdcall,
        EvictManagedTextures_stdcall,
    ];

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> DD {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return DD::ERR_INVALIDPARAMS;
        }
        let Some(iid) = crate::Ptr::<GUID>::new(riid).read(&ctx.memory) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if !d3d_state().d3d7_objects.borrow().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        let out = if iid == IID_IUNKNOWN || iid == IID_IDirect3D7 {
            this
        } else {
            0
        };
        if crate::Ptr::<u32>::new(ppv)
            .write(&mut ctx.memory, out)
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        if out == 0 {
            return DD::E_NOINTERFACE;
        }
        let mut objects = d3d_state().d3d7_objects.borrow_mut();
        let refs = objects.entry(this).or_insert(1);
        *refs += 1;
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        let mut objects = d3d_state().d3d7_objects.borrow_mut();
        let refs = objects.entry(this).or_insert(1);
        *refs += 1;
        *refs
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let remaining = {
            let objects = d3d_state().d3d7_objects.borrow();
            let Some(refs) = objects.get(&this).copied() else {
                return 0;
            };
            let remaining = refs.saturating_sub(1);
            drop(objects);
            let mut objects = d3d_state().d3d7_objects.borrow_mut();
            if remaining == 0 {
                objects.remove(&this);
            } else {
                objects.insert(this, remaining);
            }
            remaining
        };
        if remaining == 0 {
            kernel32::lock().process_heap.free(&mut ctx.memory, this);
        }
        remaining
    }

    #[win32_derive::dllexport]
    pub fn EnumDevices(
        ctx: &mut Context,
        _this: u32,
        lpEnumDevicesCallback: u32,
        lpUserArg: u32,
    ) -> DD {
        // A null-page callback would dispatch to a missing block and halt.
        if lpEnumDevicesCallback < 0x1000 {
            return DD::ERR_INVALIDPARAMS;
        }

        const DEVICES: &[(GUID, &str, &str)] = &[
            (
                IID_IDIRECT3DTNLHALDEVICE,
                "Direct3D T&L HAL\0",
                "Direct3D T&L HAL\0",
            ),
            (IID_IDIRECT3DHALDEVICE, "Direct3D HAL\0", "Direct3D HAL\0"),
            (IID_IDIRECT3DRGBDEVICE, "RGB Emulation\0", "RGB Emulation\0"),
        ];

        for &(guid, desc, name) in DEVICES {
            let Some(desc_addr) = crate::ddraw::alloc_string(ctx, desc) else {
                return DD::ERR_OUTOFMEMORY;
            };
            let Some(name_addr) = crate::ddraw::alloc_string(ctx, name) else {
                kernel32::lock()
                    .process_heap
                    .free(&mut ctx.memory, desc_addr);
                return DD::ERR_OUTOFMEMORY;
            };
            let device = device_desc7(guid);
            let Some(dd_addr) = kernel32::lock().process_heap.try_alloc(
                &mut ctx.memory,
                std::mem::size_of::<D3DDEVICEDESC7>() as u32,
            ) else {
                let kernel32 = kernel32::lock();
                kernel32.process_heap.free(&mut ctx.memory, desc_addr);
                kernel32.process_heap.free(&mut ctx.memory, name_addr);
                return DD::ERR_OUTOFMEMORY;
            };
            ctx.memory.write(dd_addr, device);

            // LPD3DENUMDEVICESCALLBACK7 is (desc, name, devdesc, context);
            // the GUID moved into D3DDEVICEDESC7::deviceGUID for DX7.
            let callback = ctx.indirect(lpEnumDevicesCallback);
            ctx.call32_x86(callback, vec![desc_addr, name_addr, dd_addr, lpUserArg]);
            let ret = ctx.cpu.regs.eax;

            let kernel32 = kernel32::lock();
            kernel32.process_heap.free(&mut ctx.memory, desc_addr);
            kernel32.process_heap.free(&mut ctx.memory, name_addr);
            kernel32.process_heap.free(&mut ctx.memory, dd_addr);
            drop(kernel32);

            if ret == 0 {
                return DD::OK; // D3DENUMRET_CANCEL
            }
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn CreateDevice(
        ctx: &mut Context,
        this: u32,
        _riid: u32,
        lpDDS: u32,
        lplpD3DDevice: u32,
    ) -> DD {
        if !crate::ddraw::ddraw::guest_range(ctx, lplpD3DDevice, 4) {
            return DD::ERR_INVALIDPARAMS;
        }
        ctx.memory.write::<u32>(lplpD3DDevice, 0);
        if !state().surf.borrow().contains_key(&lpDDS) {
            return DD::ERR_INVALIDPARAMS;
        }
        let mut kernel32 = kernel32::lock();
        let Some(addr) = IDirect3DDevice7::new(ctx, &mut kernel32.process_heap) else {
            return DD::ERR_OUTOFMEMORY;
        };
        drop(kernel32);
        d3d_state()
            .devices
            .borrow_mut()
            .insert(addr, Device::new(addr, this, lpDDS));
        // The device holds references on its Direct3D object and the
        // render-target surface it was created with.
        if let Some(refs) = d3d_state().d3d7_objects.borrow_mut().get_mut(&this) {
            *refs += 1;
        }
        if let Some(surface) = state().surf.borrow_mut().get(&lpDDS) {
            surface.borrow_mut().refs += 1;
        }
        ctx.memory.write::<u32>(lplpD3DDevice, addr);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn CreateVertexBuffer(
        ctx: &mut Context,
        _this: u32,
        lpD3DVertBufferDesc: u32,
        lplpD3DVertBuffer: u32,
        _dwFlags: u32,
    ) -> DD {
        if !crate::ddraw::ddraw::guest_range(ctx, lplpD3DVertBuffer, 4) {
            return DD::ERR_INVALIDPARAMS;
        }
        ctx.memory.write::<u32>(lplpD3DVertBuffer, 0);
        let Some(desc) =
            crate::Ptr::<D3DVERTEXBUFFERDESC>::new(lpD3DVertBufferDesc).read(&ctx.memory)
        else {
            return DD::ERR_INVALIDPARAMS;
        };
        if desc.dwSize != std::mem::size_of::<D3DVERTEXBUFFERDESC>() as u32 {
            return DD::ERR_INVALIDPARAMS;
        }
        let Some(data_len) = desc.dwNumVertices.checked_mul(vertex_size(desc.dwFVF)) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let mut kernel32 = kernel32::lock();
        let Some(data) = kernel32
            .process_heap
            .try_alloc(&mut ctx.memory, data_len.max(4))
        else {
            return DD::ERR_OUTOFMEMORY;
        };
        let Some(end) = data.checked_add(data_len) else {
            return DD::ERR_GENERIC;
        };
        let Some(buf) = ctx.memory.bytes.get_mut(data as usize..end as usize) else {
            return DD::ERR_GENERIC;
        };
        buf.fill(0);
        let Some(addr) = IDirect3DVertexBuffer7::new(ctx, &mut kernel32.process_heap) else {
            return DD::ERR_OUTOFMEMORY;
        };
        drop(kernel32);
        d3d_state().vertex_buffers.borrow_mut().insert(
            addr,
            VertexBuffer {
                addr,
                refs: 1,
                desc,
                data,
                data_len,
            },
        );
        ctx.memory.write::<u32>(lplpD3DVertBuffer, addr);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn EnumZBufferFormats(
        ctx: &mut Context,
        _this: u32,
        _riidDevice: u32,
        lpEnumCallback: u32,
        lpContext: u32,
    ) -> DD {
        // A null-page callback would dispatch to a missing block and halt.
        if lpEnumCallback < 0x1000 {
            return DD::ERR_INVALIDPARAMS;
        }
        for fmt in zbuffer_formats() {
            let Some(addr) = kernel32::lock()
                .process_heap
                .try_alloc(&mut ctx.memory, std::mem::size_of::<DDPIXELFORMAT>() as u32)
            else {
                return DD::ERR_OUTOFMEMORY;
            };
            ctx.memory.write(addr, fmt);
            let callback = ctx.indirect(lpEnumCallback);
            ctx.call32_x86(callback, vec![addr, lpContext]);
            let ret = ctx.cpu.regs.eax;
            kernel32::lock().process_heap.free(&mut ctx.memory, addr);
            if ret == 0 {
                return DD::OK;
            }
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn EvictManagedTextures(_ctx: &mut Context, _this: u32) -> DD {
        DD::OK
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context, heap: &mut Heap) -> Option<u32> {
        if unsafe { VTABLE } == 0 {
            return None;
        }
        let addr = heap.try_alloc(&mut ctx.memory, 4)?;
        ctx.memory.write(addr, unsafe { VTABLE });
        d3d_state().d3d7_objects.borrow_mut().insert(addr, 1);
        Some(addr)
    }
}

pub mod IDirect3DDevice7 {
    use super::*;

    pub const VTABLE_ENTRIES: [&str; 49] = [
        "QueryInterface",
        "AddRef",
        "Release",
        "GetCaps",
        "EnumTextureFormats",
        "BeginScene",
        "EndScene",
        "GetDirect3D",
        "SetRenderTarget",
        "GetRenderTarget",
        "Clear",
        "SetTransform",
        "GetTransform",
        "SetViewport",
        "MultiplyTransform",
        "GetViewport",
        "SetMaterial",
        "GetMaterial",
        "SetLight",
        "GetLight",
        "SetRenderState",
        "GetRenderState",
        "BeginStateBlock",
        "EndStateBlock",
        "PreLoad",
        "DrawPrimitive",
        "DrawIndexedPrimitive",
        "SetClipStatus",
        "GetClipStatus",
        "DrawPrimitiveStrided",
        "DrawIndexedPrimitiveStrided",
        "DrawPrimitiveVB",
        "DrawIndexedPrimitiveVB",
        "ComputeSphereVisibility",
        "GetTexture",
        "SetTexture",
        "GetTextureStageState",
        "SetTextureStageState",
        "ValidateDevice",
        "ApplyStateBlock",
        "CaptureStateBlock",
        "DeleteStateBlock",
        "CreateStateBlock",
        "Load",
        "LightEnable",
        "GetLightEnable",
        "SetClipPlane",
        "GetClipPlane",
        "GetInfo",
    ];

    pub const VTABLE_FUNCS: [runtime::ContFn; 49] = [
        QueryInterface_stdcall,
        AddRef_stdcall,
        Release_stdcall,
        GetCaps_stdcall,
        EnumTextureFormats_stdcall,
        BeginScene_stdcall,
        EndScene_stdcall,
        GetDirect3D_stdcall,
        SetRenderTarget_stdcall,
        GetRenderTarget_stdcall,
        Clear_stdcall,
        SetTransform_stdcall,
        GetTransform_stdcall,
        SetViewport_stdcall,
        MultiplyTransform_stdcall,
        GetViewport_stdcall,
        SetMaterial_stdcall,
        GetMaterial_stdcall,
        SetLight_stdcall,
        GetLight_stdcall,
        SetRenderState_stdcall,
        GetRenderState_stdcall,
        BeginStateBlock_stdcall,
        EndStateBlock_stdcall,
        PreLoad_stdcall,
        DrawPrimitive_stdcall,
        DrawIndexedPrimitive_stdcall,
        SetClipStatus_stdcall,
        GetClipStatus_stdcall,
        DrawPrimitiveStrided_stdcall,
        DrawIndexedPrimitiveStrided_stdcall,
        DrawPrimitiveVB_stdcall,
        DrawIndexedPrimitiveVB_stdcall,
        ComputeSphereVisibility_stdcall,
        GetTexture_stdcall,
        SetTexture_stdcall,
        GetTextureStageState_stdcall,
        SetTextureStageState_stdcall,
        ValidateDevice_stdcall,
        ApplyStateBlock_stdcall,
        CaptureStateBlock_stdcall,
        DeleteStateBlock_stdcall,
        CreateStateBlock_stdcall,
        Load_stdcall,
        LightEnable_stdcall,
        GetLightEnable_stdcall,
        SetClipPlane_stdcall,
        GetClipPlane_stdcall,
        GetInfo_stdcall,
    ];

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> DD {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return DD::ERR_INVALIDPARAMS;
        }
        if !d3d_state().devices.borrow().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        let Some(iid) = crate::Ptr::<GUID>::new(riid).read(&ctx.memory) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let out = if iid == IID_IUNKNOWN || iid == IID_IDIRECT3DDEVICE7 {
            this
        } else {
            0
        };
        if crate::Ptr::<u32>::new(ppv)
            .write(&mut ctx.memory, out)
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        if out == 0 {
            return DD::E_NOINTERFACE;
        }
        if let Some(device) = d3d_state().devices.borrow_mut().get_mut(&this) {
            device.refs += 1;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        let mut devices = d3d_state().devices.borrow_mut();
        let Some(device) = devices.get_mut(&this) else {
            return 0;
        };
        device.refs += 1;
        device.refs
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let (remaining, held_surfs, held_d3d) = {
            let mut devices = d3d_state().devices.borrow_mut();
            let Some(device) = devices.get_mut(&this) else {
                return 0;
            };
            device.refs = device.refs.saturating_sub(1);
            let remaining = device.refs;
            if remaining == 0 {
                let device = devices.remove(&this).unwrap();
                let mut held: Vec<u32> = device.bound_textures();
                if device.render_target != 0 {
                    held.push(device.render_target);
                }
                (remaining, held, device.d3d)
            } else {
                (remaining, Vec::new(), 0)
            }
        };
        if remaining == 0 {
            // The device held a reference on every bound texture, on the
            // render target, and on its Direct3D object; drop them all
            // along with the interface block.
            for surface in held_surfs {
                crate::ddraw::ddraw::release_surface(ctx, surface);
            }
            if held_d3d != 0 {
                IDirect3D7::Release(ctx, held_d3d);
            }
            kernel32::lock().process_heap.free(&mut ctx.memory, this);
        }
        remaining
    }

    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpD3DDevDesc: u32) -> DD {
        if lpD3DDevDesc == 0 || !d3d_state().devices.borrow().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        ctx.memory
            .write(lpD3DDevDesc, device_desc7(IID_IDIRECT3DTNLHALDEVICE));
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn EnumTextureFormats(
        ctx: &mut Context,
        this: u32,
        lpd3dEnumPixelProc: u32,
        lpArg: u32,
    ) -> DD {
        // A null-page callback would dispatch to a missing block and halt.
        if lpd3dEnumPixelProc < 0x1000 || !d3d_state().devices.borrow().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        for fmt in texture_formats() {
            let Some(addr) = kernel32::lock()
                .process_heap
                .try_alloc(&mut ctx.memory, std::mem::size_of::<DDPIXELFORMAT>() as u32)
            else {
                return DD::ERR_OUTOFMEMORY;
            };
            ctx.memory.write(addr, fmt);
            let callback = ctx.indirect(lpd3dEnumPixelProc);
            ctx.call32_x86(callback, vec![addr, lpArg]);
            let ret = ctx.cpu.regs.eax;
            kernel32::lock().process_heap.free(&mut ctx.memory, addr);
            if ret == 0 {
                return DD::OK;
            }
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn BeginScene(_ctx: &mut Context, this: u32) -> DD {
        log::debug!("BeginScene dev={this:#x}");
        if let Some(device) = d3d_state().devices.borrow_mut().get_mut(&this) {
            device.in_scene = true;
            // A new scene starts a new clear epoch: the first in-scene
            // clear must be allowed to fill even if the previous frame's
            // draws left `drew` set (once latched, the skip path could
            // never reset it and every later clear was zbuf-only).
            device.drew = false;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn EndScene(_ctx: &mut Context, this: u32) -> DD {
        log::debug!("EndScene dev={this:#x}");
        // The queue is left alone: the next observation point (the flip)
        // drains it in submission order, and deferring saves one
        // spawn+join round per frame.
        if let Some(device) = d3d_state().devices.borrow_mut().get_mut(&this) {
            device.in_scene = false;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetDirect3D(ctx: &mut Context, this: u32, lplpD3D: u32) -> DD {
        if lplpD3D == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let devices = d3d_state().devices.borrow();
        let Some(device) = devices.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let d3d = device.d3d;
        drop(devices);
        // The returned interface is AddRefed to match COM lifetime rules.
        if let Some(refs) = d3d_state().d3d7_objects.borrow_mut().get_mut(&d3d) {
            *refs += 1;
        }
        if crate::Ptr::<u32>::new(lplpD3D)
            .write(&mut ctx.memory, d3d)
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetRenderTarget(
        ctx: &mut Context,
        this: u32,
        lpNewRenderTarget: u32,
        _dwFlags: u32,
    ) -> DD {
        if !state().surf.borrow().contains_key(&lpNewRenderTarget) {
            return DD::ERR_INVALIDPARAMS;
        }
        let previous = {
            let mut devices = d3d_state().devices.borrow_mut();
            let Some(device) = devices.get_mut(&this) else {
                return DD::ERR_INVALIDPARAMS;
            };
            log::debug!("SetRenderTarget: dev={this:#x} rt={lpNewRenderTarget:#x}");
            // No epoch bump: the render target is part of the snapshot
            // cache key, so a rebind selects a different entry.
            std::mem::replace(&mut device.render_target, lpNewRenderTarget)
        };
        // The device holds a reference on the render target: AddRef the new
        // binding and release the one it replaced.
        if let Some(surface) = state().surf.borrow_mut().get(&lpNewRenderTarget) {
            surface.borrow_mut().refs += 1;
        }
        if previous != 0 {
            crate::ddraw::ddraw::release_surface(ctx, previous);
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetRenderTarget(ctx: &mut Context, this: u32, lplpRenderTarget: u32) -> DD {
        if lplpRenderTarget == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let devices = d3d_state().devices.borrow();
        let Some(device) = devices.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let render_target = device.render_target;
        drop(devices);
        // The returned interface is AddRefed to match COM lifetime rules.
        if let Some(surface) = state().surf.borrow_mut().get(&render_target) {
            surface.borrow_mut().refs += 1;
        }
        ctx.memory.write::<u32>(lplpRenderTarget, render_target);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn Clear(
        ctx: &mut Context,
        this: u32,
        dwCount: u32,
        lpRects: u32,
        dwFlags: u32,
        dwColor: u32,
        dvZ: u32,
        _dwStencil: u32,
    ) -> DD {
        const D3DCLEAR_TARGET: u32 = 0x00000001;
        const D3DCLEAR_ZBUFFER: u32 = 0x00000002;
        if dwFlags & (D3DCLEAR_TARGET | D3DCLEAR_ZBUFFER) == 0 {
            return DD::OK;
        }
        let (surface_addr, skip_target, clip) = {
            let devices = d3d_state().devices.borrow();
            let Some(device) = devices.get(&this) else {
                return DD::ERR_INVALIDPARAMS;
            };
            // MM2 issues a second full-target Clear mid-scene after the world
            // pass; on real hardware that would erase the frame, so the only
            // consistent reading is that this clear is meant to refresh just
            // the depth buffer for the HUD pass. Skip the color fill once
            // geometry has landed since the last clear. `drew` is marked on
            // this thread at draw-call time, so no producer wait is needed
            // to observe it.
            let skip = device.in_scene && device.drew && !ENV_KNOBS.no_clear_skip;
            // A D3D7 Clear never writes outside the device's viewport: with
            // no rect list it covers the whole viewport, and an explicit
            // list is clipped against it (wined3d derives draw_rect from the
            // active viewport the same way). MM2 relies on this — the minimap
            // and loading-band clears run under a sub-viewport and must not
            // erase the rest of the render target.
            let clip = device.viewport.map(|v| {
                (
                    v.dwX as i32,
                    v.dwY as i32,
                    v.dwX.saturating_add(v.dwWidth) as i32,
                    v.dwY.saturating_add(v.dwHeight) as i32,
                )
            });
            (device.render_target, skip, clip)
        };
        log::debug!(
            "Clear: dev={this:#x} rt={surface_addr:#x} flags={dwFlags:#x} count={dwCount} rects={lpRects:#x} color={dwColor:#x} z={:#x} skip={}",
            dvZ,
            skip_target
        );
        let surf = {
            let surfs = state().surf.borrow();
            let Some(surf) = surfs.get(&surface_addr) else {
                return DD::ERR_INVALIDPARAMS;
            };
            surf.clone()
        };
        // The rect list restricts the clear; none means the whole surface.
        // D3DRECT is {x1,y1,x2,y2} i32s, 16 bytes each.
        let rects: Vec<(i32, i32, i32, i32)> = if dwCount != 0 && lpRects != 0 {
            let Some(bytes) = dwCount.checked_mul(16) else {
                return DD::ERR_INVALIDPARAMS;
            };
            if !crate::ddraw::ddraw::guest_range(ctx, lpRects, bytes) {
                return DD::ERR_INVALIDPARAMS;
            }
            (0..dwCount)
                .map(|i| {
                    let base = lpRects + i * 16;
                    (
                        ctx.memory.read::<i32>(base),
                        ctx.memory.read::<i32>(base + 4),
                        ctx.memory.read::<i32>(base + 8),
                        ctx.memory.read::<i32>(base + 12),
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        // Resolve the pixel regions this Clear covers. With no rect list
        // the region is the active viewport — the whole surface when no
        // viewport is set; an explicit list is clipped against it.
        let regions = clear_regions(&rects, clip);
        if regions.is_empty() {
            return DD::OK;
        }
        // Collect the (surface, fill) pairs this Clear applies. They land
        // either as one queued fill command — ordered between the draws
        // already submitted and the ones still coming — or immediately
        // for rect lists and the serial raster.
        let mut fills: Vec<(std::rc::Rc<RefCell<crate::ddraw::Surface>>, FillMode)> = Vec::new();
        if dwFlags & D3DCLEAR_ZBUFFER != 0 {
            // The z-buffer is the DDSCAPS_ZBUFFER surface attached to the
            // render target; store dvZ packed into its declared depth field.
            let zbuf = {
                let rt = surf.borrow();
                rt.attachments
                    .iter()
                    .find(|s| s.borrow().caps.dwCaps.contains(DDSCAPS::ZBUFFER))
                    .cloned()
            };
            if let Some(zbuf) = zbuf {
                let (bpp, mask) = {
                    let zsurf = zbuf.borrow();
                    log::debug!(
                        "Clear zbuf: surf={:#x} {}x{} bpp={} pixels={:#x} rt={}x{}",
                        zsurf.addr,
                        zsurf.width,
                        zsurf.height,
                        zsurf.bytes_per_pixel,
                        zsurf.pixels.unwrap_or(0),
                        surf.borrow().width,
                        surf.borrow().height,
                    );
                    let mask = if zsurf.pixel_format.dwFlags & 0x400 != 0 {
                        zsurf.pixel_format.dwGBitMask
                    } else {
                        0
                    };
                    (zsurf.bytes_per_pixel, mask)
                };
                if !(1..=4).contains(&bpp) {
                    log::debug!("Clear zbuf: unsupported {bpp}-byte depth elements");
                } else {
                    let mask = if mask != 0 {
                        mask
                    } else {
                        u32::MAX >> ((4 - bpp.min(4)) * 8)
                    };
                    let z = depth_to_field(f32::from_bits(dvZ), mask);
                    if mask == u32::MAX >> ((4 - bpp.min(4)) * 8) {
                        // The depth field spans the whole element, so the
                        // clear is a plain repeated-byte fill.
                        let mut pat = [0u8; 8];
                        pat[..bpp as usize].copy_from_slice(&z.to_le_bytes()[..bpp as usize]);
                        fills.push((zbuf, FillMode::Pat { pat, plen: bpp }));
                    } else {
                        fills.push((zbuf, FillMode::Masked { val: z, mask, bpp }));
                    }
                }
            } else {
                log::debug!("Clear zbuf: no z-buffer attached to {surface_addr:#x}");
            }
        }
        if dwFlags & D3DCLEAR_TARGET != 0 && !skip_target {
            if let Some(device) = d3d_state().devices.borrow_mut().get_mut(&this) {
                device.drew = false;
            }
            let mode = match surf.borrow().bytes_per_pixel {
                4 => {
                    let mut pat = [0u8; 8];
                    pat[..4].copy_from_slice(&dwColor.to_le_bytes());
                    FillMode::Pat { pat, plen: 4 }
                }
                2 => {
                    let r = ((dwColor >> 16) & 0xFF) as u16;
                    let g = ((dwColor >> 8) & 0xFF) as u16;
                    let b = (dwColor & 0xFF) as u16;
                    let pixel: u16 = ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3);
                    let mut pat = [0u8; 8];
                    pat[..2].copy_from_slice(&pixel.to_le_bytes());
                    FillMode::Pat { pat, plen: 2 }
                }
                _ => FillMode::Pat {
                    pat: [0; 8],
                    plen: 1,
                },
            };
            fills.push((surf.clone(), mode));
        }
        if fills.is_empty() {
            return DD::OK;
        }
        if rects.is_empty() && ENV_KNOBS.par_threads > 1 {
            // Defer the fill into the raster queue: per-class row order
            // places it after the draws already queued and before the
            // ones still coming, so the guest keeps running instead of
            // stalling here on a full drain. Each region becomes a
            // row-band job clipped to the surface.
            let mut jobs = Vec::with_capacity(fills.len());
            for (s, mode) in &fills {
                let mut surf = s.borrow_mut();
                let Some(addr) = surf.lock(&mut ctx.memory) else {
                    continue;
                };
                let bpp = surf.bytes_per_pixel;
                let pitch = surf.width * bpp;
                for &(x1, y1, x2, y2) in &regions {
                    let left = x1.clamp(0, surf.width as i32);
                    let right = x2.clamp(0, surf.width as i32);
                    let top = y1.clamp(0, surf.height as i32);
                    let bottom = y2.clamp(0, surf.height as i32);
                    if right <= left || bottom <= top {
                        continue;
                    }
                    jobs.push(FillJob {
                        addr: addr + top as u32 * pitch + left as u32 * bpp,
                        pitch,
                        row_bytes: (right - left) as u32 * bpp,
                        rows: (bottom - top) as u32,
                        row0: top as u32,
                        mode: *mode,
                    });
                }
            }
            if jobs.is_empty() {
                return DD::OK;
            }
            // The fill's write spans — a queued draw sampling one of
            // them must land its reads first; that hazard check runs in
            // `submit_fill`, on the producer when it's active so it sees
            // every earlier-submitted draw.
            let spans: Vec<std::ops::Range<u32>> = jobs
                .iter()
                .map(|j| j.addr..j.addr.saturating_add(j.rows * j.pitch))
                .collect();
            let max_rows = jobs.iter().map(|j| j.row0 + j.rows).max().unwrap_or(0);
            let cmd = DrawCmd {
                prim: 0,
                fvf: 0,
                vcount: 0,
                t: RastTargets::default(),
                zbuf_addr: 0,
                zbuf_mask: 0,
                zstride: 0,
                stride: 0,
                tris: Vec::new(),
                seg_verts: Vec::new(),
                cls_tris: Vec::new(),
                cls_off: [0; PLAN_MOD + 1],
                fill: Some(jobs),
                copy: None,
                min_y: 0,
                max_y: max_rows as i32,
                pixels_written: AtomicU32::new(0),
                last_color: AtomicU32::new(0),
                probe_hit: AtomicBool::new(false),
                probe_miss: AtomicBool::new(false),
            };
            if !ENV_KNOBS.no_producer {
                // Dispatch order is submission order — draws expanding
                // ahead of this job are submitted first by the submitter.
                wait_backpressure();
                dispatch_job(
                    &ctx.memory,
                    ProdJob::Cmd(Box::new(cmd), (spans, Vec::new())),
                );
                return DD::OK;
            }
            submit_fill(&mut ctx.memory, cmd, (spans, Vec::new()));
            return DD::OK;
        }
        // Immediate path — the queued draws must land before the fill
        // (and the flush publishes their drew_since_clear flags).
        flush_raster_at(&mut ctx.memory, "clear");
        for (s, mode) in &fills {
            clear_fill(ctx, s, &regions, *mode);
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetTransform(ctx: &mut Context, this: u32, dwState: u32, lpMatrix: u32) -> DD {
        if !crate::ddraw::ddraw::guest_range(ctx, lpMatrix, 64) {
            return DD::ERR_INVALIDPARAMS;
        }
        let matrix = read_matrix(&ctx.memory, lpMatrix);
        let mut devices = d3d_state().devices.borrow_mut();
        let Some(device) = devices.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let slot = transform_slot(dwState);
        if device.transforms.get(&slot) == Some(&matrix) {
            return DD::OK;
        }
        bump_rast_epoch();
        device.transforms.insert(slot, matrix);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetTransform(ctx: &mut Context, this: u32, dwState: u32, lpMatrix: u32) -> DD {
        if !crate::ddraw::ddraw::guest_range(ctx, lpMatrix, 64) {
            return DD::ERR_INVALIDPARAMS;
        }
        let devices = d3d_state().devices.borrow();
        let Some(device) = devices.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let mut matrix = [0.0f32; 16];
        for i in 0..4 {
            matrix[i * 4 + i] = 1.0; // unset transforms read back as identity
        }
        if let Some(m) = device.transforms.get(&transform_slot(dwState)) {
            matrix = *m;
        }
        write_matrix(&mut ctx.memory, lpMatrix, matrix);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetViewport(ctx: &mut Context, this: u32, lpViewport: u32) -> DD {
        let Some(viewport) = crate::Ptr::<D3DVIEWPORT7>::new(lpViewport).read(&ctx.memory) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let mut devices = d3d_state().devices.borrow_mut();
        let Some(device) = devices.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        bump_rast_epoch();
        device.viewport = Some(viewport);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn MultiplyTransform(ctx: &mut Context, this: u32, dwState: u32, lpMatrix: u32) -> DD {
        if !crate::ddraw::ddraw::guest_range(ctx, lpMatrix, 64) {
            return DD::ERR_INVALIDPARAMS;
        }
        let rhs = read_matrix(&ctx.memory, lpMatrix);
        let mut devices = d3d_state().devices.borrow_mut();
        let Some(device) = devices.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let mut cur = [0.0f32; 16];
        for i in 0..4 {
            cur[i * 4 + i] = 1.0;
        }
        if let Some(m) = device.transforms.get(&transform_slot(dwState)) {
            cur = *m;
        }
        let out = mat_mul(cur, rhs);
        if device.transforms.get(&transform_slot(dwState)) == Some(&out) {
            return DD::OK;
        }
        bump_rast_epoch();
        device.transforms.insert(transform_slot(dwState), out);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetViewport(ctx: &mut Context, this: u32, lpViewport: u32) -> DD {
        if !crate::ddraw::ddraw::guest_range(
            ctx,
            lpViewport,
            std::mem::size_of::<D3DVIEWPORT7>() as u32,
        ) {
            return DD::ERR_INVALIDPARAMS;
        }
        let devices = d3d_state().devices.borrow();
        let Some(device) = devices.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let viewport = device.viewport.unwrap_or(D3DVIEWPORT7 {
            dwX: 0,
            dwY: 0,
            dwWidth: 640,
            dwHeight: 480,
            dvMinZ: 0.0,
            dvMaxZ: 1.0,
        });
        ctx.memory.write(lpViewport, viewport);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetMaterial(ctx: &mut Context, this: u32, lpMaterial: u32) -> DD {
        let Some(material) = crate::Ptr::<D3DMATERIAL7>::new(lpMaterial).read(&ctx.memory) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let mut devices = d3d_state().devices.borrow_mut();
        let Some(device) = devices.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if device.material == Some(material) {
            return DD::OK;
        }
        bump_rast_epoch();
        device.material = Some(material);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetMaterial(ctx: &mut Context, this: u32, lpMaterial: u32) -> DD {
        if lpMaterial == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let devices = d3d_state().devices.borrow();
        let Some(device) = devices.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let material = device.material.unwrap_or_default();
        if crate::Ptr::<D3DMATERIAL7>::new(lpMaterial)
            .write(&mut ctx.memory, material)
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetLight(ctx: &mut Context, this: u32, dwLightIndex: u32, lpLight: u32) -> DD {
        if lpLight == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        if !crate::ddraw::ddraw::guest_range(ctx, lpLight, D3DLIGHT7_SIZE as u32) {
            return DD::ERR_INVALIDPARAMS;
        }
        let mut light = [0u8; D3DLIGHT7_SIZE];
        let start = lpLight as usize;
        let end = start + D3DLIGHT7_SIZE;
        let Some(src) = ctx.memory.bytes.get(start..end) else {
            return DD::ERR_INVALIDPARAMS;
        };
        light.copy_from_slice(src);
        let mut devices = d3d_state().devices.borrow_mut();
        let Some(device) = devices.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if device.lights.get(&dwLightIndex) == Some(&light) {
            return DD::OK;
        }
        bump_rast_epoch();
        device.lights.insert(dwLightIndex, light);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetLight(ctx: &mut Context, this: u32, dwLightIndex: u32, lpLight: u32) -> DD {
        if lpLight == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let devices = d3d_state().devices.borrow();
        let Some(device) = devices.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let Some(light) = device.lights.get(&dwLightIndex) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if !crate::ddraw::ddraw::guest_range(ctx, lpLight, D3DLIGHT7_SIZE as u32) {
            return DD::ERR_INVALIDPARAMS;
        }
        let start = lpLight as usize;
        let end = start + D3DLIGHT7_SIZE;
        let Some(dst) = ctx.memory.bytes.get_mut(start..end) else {
            return DD::ERR_INVALIDPARAMS;
        };
        dst.copy_from_slice(light);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetRenderState(_ctx: &mut Context, this: u32, dwState: u32, dwValue: u32) -> DD {
        let mut devices = d3d_state().devices.borrow_mut();
        let Some(device) = devices.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        device.set_render_state(dwState, dwValue);
        if !HANDLED_RENDER_STATES.contains(&dwState) {
            warn_unhandled_render_state(dwState, dwValue);
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetRenderState(ctx: &mut Context, this: u32, dwState: u32, lpdwRenderState: u32) -> DD {
        if lpdwRenderState == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let devices = d3d_state().devices.borrow();
        let Some(device) = devices.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let value = device.render_state(dwState);
        if crate::Ptr::<u32>::new(lpdwRenderState)
            .write(&mut ctx.memory, value)
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn BeginStateBlock(_ctx: &mut Context, this: u32) -> DD {
        if !d3d_state().devices.borrow().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn EndStateBlock(ctx: &mut Context, this: u32, lpdwBlockHandle: u32) -> DD {
        if lpdwBlockHandle == 0 || !d3d_state().devices.borrow().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        if crate::Ptr::<u32>::new(lpdwBlockHandle)
            .write(&mut ctx.memory, d3d_state().alloc_state_block())
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn PreLoad(_ctx: &mut Context, _this: u32, _lpddsTexture: u32) -> DD {
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn DrawPrimitive(
        ctx: &mut Context,
        this: u32,
        dptPrimitiveType: u32,
        dwVertexTypeDesc: u32,
        lpvVertices: u32,
        dwVertexCount: u32,
        _dwFlags: u32,
    ) -> DD {
        log::debug!(
            "DrawPrimitive: prim={} fvf={:#x} vaddr={:#x} vcount={}",
            dptPrimitiveType,
            dwVertexTypeDesc,
            lpvVertices,
            dwVertexCount
        );
        log_vertex_start(ctx, lpvVertices, dwVertexCount, dwVertexTypeDesc);
        rasterize(
            ctx,
            this,
            dptPrimitiveType,
            dwVertexTypeDesc,
            lpvVertices,
            dwVertexCount,
            0,
            0,
        );
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn DrawIndexedPrimitive(
        ctx: &mut Context,
        this: u32,
        dptPrimitiveType: u32,
        dwVertexTypeDesc: u32,
        lpvVertices: u32,
        dwVertexCount: u32,
        lpwIndices: u32,
        dwIndexCount: u32,
        _dwFlags: u32,
    ) -> DD {
        log::debug!(
            "DrawIndexedPrimitive: prim={} fvf={:#x} vaddr={:#x} vcount={} icount={}",
            dptPrimitiveType,
            dwVertexTypeDesc,
            lpvVertices,
            dwVertexCount,
            dwIndexCount
        );
        log_vertex_start(ctx, lpvVertices, dwVertexCount, dwVertexTypeDesc);
        rasterize(
            ctx,
            this,
            dptPrimitiveType,
            dwVertexTypeDesc,
            lpvVertices,
            dwVertexCount,
            lpwIndices,
            dwIndexCount,
        );
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetClipStatus(ctx: &mut Context, this: u32, lpD3DClipStatus: u32) -> DD {
        let Some(status) = crate::Ptr::<D3DCLIPSTATUS>::new(lpD3DClipStatus).read(&ctx.memory)
        else {
            return DD::ERR_INVALIDPARAMS;
        };
        let mut devices = d3d_state().devices.borrow_mut();
        let Some(device) = devices.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        device.clip_status = Some(status);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetClipStatus(ctx: &mut Context, this: u32, lpD3DClipStatus: u32) -> DD {
        if lpD3DClipStatus == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let devices = d3d_state().devices.borrow();
        let Some(device) = devices.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        ctx.memory
            .write(lpD3DClipStatus, device.clip_status.unwrap_or_default());
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn DrawPrimitiveStrided(
        ctx: &mut Context,
        this: u32,
        dptPrimitiveType: u32,
        dwVertexTypeDesc: u32,
        lpVertexArray: u32,
        dwVertexCount: u32,
        _dwFlags: u32,
    ) -> DD {
        log::debug!(
            "DrawPrimitiveStrided: prim={} fvf={:#x} arr={:#x} vcount={}",
            dptPrimitiveType,
            dwVertexTypeDesc,
            lpVertexArray,
            dwVertexCount
        );
        draw_strided(
            ctx,
            this,
            dptPrimitiveType,
            dwVertexTypeDesc,
            lpVertexArray,
            dwVertexCount,
            0,
            0,
        )
    }

    #[win32_derive::dllexport]
    pub fn DrawIndexedPrimitiveStrided(
        ctx: &mut Context,
        this: u32,
        dptPrimitiveType: u32,
        dwVertexTypeDesc: u32,
        lpVertexArray: u32,
        dwVertexCount: u32,
        lpwIndices: u32,
        dwIndexCount: u32,
        _dwFlags: u32,
    ) -> DD {
        log::debug!(
            "DrawIndexedPrimitiveStrided: prim={} fvf={:#x} arr={:#x} vcount={} icount={}",
            dptPrimitiveType,
            dwVertexTypeDesc,
            lpVertexArray,
            dwVertexCount,
            dwIndexCount
        );
        draw_strided(
            ctx,
            this,
            dptPrimitiveType,
            dwVertexTypeDesc,
            lpVertexArray,
            dwVertexCount,
            lpwIndices,
            dwIndexCount,
        )
    }

    #[win32_derive::dllexport]
    pub fn DrawPrimitiveVB(
        ctx: &mut Context,
        this: u32,
        dptPrimitiveType: u32,
        lpd3dVertexBuffer: u32,
        dwStartVertex: u32,
        dwNumVertices: u32,
        _dwFlags: u32,
    ) -> DD {
        let Some((addr, fvf)) = d3d_state()
            .vertex_buffers
            .borrow()
            .get(&lpd3dVertexBuffer)
            .map(|vb| (vb.data, vb.desc.dwFVF))
        else {
            return DD::ERR_INVALIDPARAMS;
        };
        log::debug!(
            "DrawPrimitiveVB: prim={} vb={:#x} start={} fvf={:#x} vcount={} data={:#x}",
            dptPrimitiveType,
            lpd3dVertexBuffer,
            dwStartVertex,
            fvf,
            dwNumVertices,
            addr
        );
        let vbase = addr.saturating_add(dwStartVertex.saturating_mul(vertex_size(fvf)));
        log_vertex_start(ctx, vbase, dwNumVertices, fvf);
        rasterize(ctx, this, dptPrimitiveType, fvf, vbase, dwNumVertices, 0, 0);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn DrawIndexedPrimitiveVB(
        ctx: &mut Context,
        this: u32,
        dptPrimitiveType: u32,
        lpd3dVertexBuffer: u32,
        dwStartVertex: u32,
        dwNumVertices: u32,
        lpwIndices: u32,
        dwIndexCount: u32,
        _dwFlags: u32,
    ) -> DD {
        let Some((addr, fvf)) = d3d_state()
            .vertex_buffers
            .borrow()
            .get(&lpd3dVertexBuffer)
            .map(|vb| (vb.data, vb.desc.dwFVF))
        else {
            return DD::ERR_INVALIDPARAMS;
        };
        log::debug!(
            "DrawIndexedPrimitiveVB: prim={} vb={:#x} start={} fvf={:#x} vcount={} icount={} data={:#x}",
            dptPrimitiveType,
            lpd3dVertexBuffer,
            dwStartVertex,
            fvf,
            dwNumVertices,
            dwIndexCount,
            addr
        );
        // DX7 index values are relative to dwStartVertex, so sliding the
        // vertex pointer by the start offset makes them index the right
        // vertices through the shared rasterize path.
        let vbase = addr.saturating_add(dwStartVertex.saturating_mul(vertex_size(fvf)));
        log_vertex_start(ctx, vbase, dwNumVertices, fvf);
        rasterize(
            ctx,
            this,
            dptPrimitiveType,
            fvf,
            vbase,
            dwNumVertices,
            lpwIndices,
            dwIndexCount,
        );
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn ComputeSphereVisibility(
        ctx: &mut Context,
        _this: u32,
        _lpCenters: u32,
        _lpRadii: u32,
        dwNumSpheres: u32,
        _dwFlags: u32,
        lpdwReturnValues: u32,
    ) -> DD {
        if !crate::ddraw::ddraw::guest_range(ctx, lpdwReturnValues, dwNumSpheres.saturating_mul(4))
        {
            return DD::ERR_INVALIDPARAMS;
        }
        for i in 0..dwNumSpheres {
            // Zero means "fully visible" in the clip-code sense, which is the
            // honest answer when no frustum planes are tracked.
            ctx.memory.write::<u32>(lpdwReturnValues + i * 4, 0);
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetTexture(ctx: &mut Context, this: u32, dwStage: u32, lplpTexture: u32) -> DD {
        if lplpTexture == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let devices = d3d_state().devices.borrow();
        let Some(device) = devices.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let texture = device.texture(dwStage);
        drop(devices);
        // The returned interface is AddRefed to match COM lifetime rules.
        if let Some(surface) = state().surf.borrow_mut().get(&texture) {
            surface.borrow_mut().refs += 1;
        }
        if crate::Ptr::<u32>::new(lplpTexture)
            .write(&mut ctx.memory, texture)
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetTexture(ctx: &mut Context, this: u32, dwStage: u32, lpTexture: u32) -> DD {
        if lpTexture != 0 && !state().surf.borrow().contains_key(&lpTexture) {
            return DD::ERR_INVALIDPARAMS;
        }
        if lpTexture != 0 && dwStage != 0 && d3d_state().seen_stages.borrow_mut().insert(dwStage) {
            log::warn!(
                "SetTexture: stage {dwStage} is bound but the rasterizer samples stage 0 only"
            );
        }
        let previous = {
            let mut devices = d3d_state().devices.borrow_mut();
            let Some(device) = devices.get_mut(&this) else {
                return DD::ERR_INVALIDPARAMS;
            };
            device.set_texture(dwStage, lpTexture)
        };
        // The device holds a reference on the bound texture: AddRef the new
        // binding and release the one it replaced.
        if lpTexture != 0
            && let Some(surface) = state().surf.borrow_mut().get(&lpTexture)
        {
            surface.borrow_mut().refs += 1;
        }
        if previous != 0 {
            crate::ddraw::ddraw::release_surface(ctx, previous);
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetTextureStageState(
        ctx: &mut Context,
        this: u32,
        dwStage: u32,
        dwState: u32,
        lpdwValue: u32,
    ) -> DD {
        if lpdwValue == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let devices = d3d_state().devices.borrow();
        let Some(device) = devices.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let value = device.tss(dwStage, dwState).unwrap_or(0);
        if crate::Ptr::<u32>::new(lpdwValue)
            .write(&mut ctx.memory, value)
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetTextureStageState(
        _ctx: &mut Context,
        this: u32,
        dwStage: u32,
        dwState: u32,
        dwValue: u32,
    ) -> DD {
        let mut devices = d3d_state().devices.borrow_mut();
        let Some(device) = devices.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        device.set_tss(dwStage, dwState, dwValue);
        // The rasterizer composites stage 0 only, so a stage-1+ write only
        // signals a real gap when it selects a blending operation (COLOROP/
        // ALPHAOP to a non-D3DTOP_DISABLE op) — the game intends multi-stage
        // texturing there. Address/filter/coord writes on a disabled stage
        // are inert store-only config; MM2 programs stage 1's WRAP addressing
        // once at setup and never binds a stage-1 texture or op.
        let gap = if dwStage == 0 {
            !HANDLED_TEXTURE_STAGE_STATES.contains(&dwState)
        } else {
            // D3DTSS_COLOROP = 1, D3DTSS_ALPHAOP = 4; D3DTOP_DISABLE = 1.
            matches!(dwState, 1 | 4) && dwValue != 1
        };
        if gap {
            warn_unhandled_texture_stage_state(dwStage, dwState, dwValue);
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn ValidateDevice(ctx: &mut Context, this: u32, lpdwPasses: u32) -> DD {
        if lpdwPasses == 0 || !d3d_state().devices.borrow().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        // The modelled device imposes no texture-stage conflicts; one pass.
        if crate::Ptr::<u32>::new(lpdwPasses)
            .write(&mut ctx.memory, 1)
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn ApplyStateBlock(_ctx: &mut Context, this: u32, dwBlockHandle: u32) -> DD {
        if !d3d_state().devices.borrow().contains_key(&this)
            || !d3d_state().state_blocks.borrow().contains(&dwBlockHandle)
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn CaptureStateBlock(_ctx: &mut Context, this: u32, dwBlockHandle: u32) -> DD {
        if !d3d_state().devices.borrow().contains_key(&this)
            || !d3d_state().state_blocks.borrow().contains(&dwBlockHandle)
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn DeleteStateBlock(_ctx: &mut Context, this: u32, dwBlockHandle: u32) -> DD {
        if !d3d_state().devices.borrow().contains_key(&this)
            || !d3d_state().state_blocks.borrow_mut().remove(&dwBlockHandle)
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn CreateStateBlock(
        ctx: &mut Context,
        this: u32,
        _d3dsbType: u32,
        lpdwBlockHandle: u32,
    ) -> DD {
        if lpdwBlockHandle == 0 || !d3d_state().devices.borrow().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        if crate::Ptr::<u32>::new(lpdwBlockHandle)
            .write(&mut ctx.memory, d3d_state().alloc_state_block())
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn Load(
        ctx: &mut Context,
        _this: u32,
        lpDestTex: u32,
        lpDestPoint: u32,
        lpSrcTex: u32,
        lprcSrcRect: u32,
        _dwFlags: u32,
    ) -> DD {
        // Both textures are IDirectDrawSurface7 interface addresses. Loading a
        // level onto itself is a documented no-op.
        if lpDestTex == lpSrcTex {
            return DD::OK;
        }
        // The destination texture's pixels are rewritten by the copies
        // below — `blit_copy` owns the raster-queue hazard itself: the
        // same-format path defers through `defer_blit` (submit_fill's
        // span checks order it against queued draws), and the staged
        // path flushes before touching pixels.
        let (dst_rc, src_rc) = {
            let surfaces = state().surf.borrow();
            (
                surfaces.get(&lpDestTex).cloned(),
                surfaces.get(&lpSrcTex).cloned(),
            )
        };
        let (Some(dst_rc), Some(src_rc)) = (dst_rc, src_rc) else {
            return DD::ERR_INVALIDPARAMS;
        };

        // lpDestPoint is a POINT; null is the origin. A null rect means the
        // whole source level.
        let (mut dx, mut dy) = if lpDestPoint != 0 {
            if !crate::ddraw::ddraw::guest_range(ctx, lpDestPoint, 8) {
                return DD::ERR_INVALIDPARAMS;
            }
            (
                ctx.memory.read::<i32>(lpDestPoint),
                ctx.memory.read::<i32>(lpDestPoint + 4),
            )
        } else {
            (0, 0)
        };
        let mut src_rect = crate::ddraw::ddraw::read_rect(ctx, lprcSrcRect);

        // Load cascades through every mip level the two chains have in
        // common, halving the rect and point at each step.
        let mut dst_level = dst_rc;
        let mut src_level = src_rc;
        loop {
            let (w, h) = match &src_rect {
                Some(r) => (r.right - r.left, r.bottom - r.top),
                None => {
                    let src = src_level.borrow();
                    (src.width as i32, src.height as i32)
                }
            };
            let dst_rect = RECT {
                left: dx,
                top: dy,
                right: dx + w,
                bottom: dy + h,
            };
            // Copy the addresses out first: `blit_copy` borrows both surfaces
            // mutably, which would conflict with a `Ref` held across the call.
            let dst_addr = dst_level.borrow().addr;
            let src_addr = src_level.borrow().addr;
            crate::ddraw::ddraw::blit_copy(
                ctx,
                dst_addr,
                Some(dst_rect),
                src_addr,
                src_rect,
                None,
                None,
            );

            // Follow the next mip level on each chain; a non-MIPMAP
            // attachment (e.g. a z-buffer) is not a sub-level.
            let next = {
                let next_mip = |s: &std::rc::Rc<RefCell<crate::ddraw::Surface>>| {
                    s.borrow()
                        .attachments
                        .iter()
                        .find(|a| a.borrow().caps.dwCaps.contains(DDSCAPS::MIPMAP))
                        .cloned()
                };
                match (next_mip(&dst_level), next_mip(&src_level)) {
                    (Some(d), Some(s)) => (d, s),
                    _ => break,
                }
            };
            dst_level = next.0;
            src_level = next.1;
            src_rect = src_rect.map(|r| RECT {
                left: r.left / 2,
                top: r.top / 2,
                right: r.right / 2,
                bottom: r.bottom / 2,
            });
            dx /= 2;
            dy /= 2;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn LightEnable(_ctx: &mut Context, this: u32, dwLightIndex: u32, bEnable: u32) -> DD {
        let mut devices = d3d_state().devices.borrow_mut();
        let Some(device) = devices.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let enabled = bEnable != 0;
        if device.lights_enabled.get(&dwLightIndex) == Some(&enabled) {
            return DD::OK;
        }
        bump_rast_epoch();
        device.lights_enabled.insert(dwLightIndex, enabled);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetLightEnable(ctx: &mut Context, this: u32, dwLightIndex: u32, pbEnable: u32) -> DD {
        if pbEnable == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let devices = d3d_state().devices.borrow();
        let Some(device) = devices.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let enabled = *device.lights_enabled.get(&dwLightIndex).unwrap_or(&false) as u32;
        if crate::Ptr::<u32>::new(pbEnable)
            .write(&mut ctx.memory, enabled)
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn SetClipPlane(ctx: &mut Context, this: u32, dwIndex: u32, pPlaneEquation: u32) -> DD {
        if !crate::ddraw::ddraw::guest_range(ctx, pPlaneEquation, 16) {
            return DD::ERR_INVALIDPARAMS;
        }
        let plane = ctx.memory.read::<[f32; 4]>(pPlaneEquation);
        let mut devices = d3d_state().devices.borrow_mut();
        let Some(device) = devices.get_mut(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        device.clip_planes.insert(dwIndex, plane);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetClipPlane(ctx: &mut Context, this: u32, dwIndex: u32, pPlaneEquation: u32) -> DD {
        if pPlaneEquation == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        let devices = d3d_state().devices.borrow();
        let Some(device) = devices.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let Some(plane) = device.clip_planes.get(&dwIndex) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if !crate::ddraw::ddraw::guest_range(ctx, pPlaneEquation, 16) {
            return DD::ERR_INVALIDPARAMS;
        }
        ctx.memory.write::<[f32; 4]>(pPlaneEquation, *plane);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetInfo(
        _ctx: &mut Context,
        _this: u32,
        _dwDevInfoID: u32,
        _pDevInfoStruct: u32,
        _dwSize: u32,
    ) -> DD {
        // The device-info query is a developer/driver detail; there is no
        // debug info to report.
        DD::ERR_GENERIC
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context, heap: &mut Heap) -> Option<u32> {
        if unsafe { VTABLE } == 0 {
            return None;
        }
        let addr = heap.try_alloc(&mut ctx.memory, 4)?;
        ctx.memory.write(addr, unsafe { VTABLE });
        Some(addr)
    }
}

pub mod IDirect3DVertexBuffer7 {
    use super::*;

    pub const VTABLE_ENTRIES: [&str; 9] = [
        "QueryInterface",
        "AddRef",
        "Release",
        "Lock",
        "Unlock",
        "ProcessVertices",
        "ProcessVerticesStrided",
        "GetVertexBufferDesc",
        "Optimize",
    ];

    pub const VTABLE_FUNCS: [runtime::ContFn; 9] = [
        QueryInterface_stdcall,
        AddRef_stdcall,
        Release_stdcall,
        Lock_stdcall,
        Unlock_stdcall,
        ProcessVertices_stdcall,
        ProcessVerticesStrided_stdcall,
        GetVertexBufferDesc_stdcall,
        Optimize_stdcall,
    ];

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> DD {
        if !crate::ddraw::guest_range(ctx, ppv, 4) {
            return DD::ERR_INVALIDPARAMS;
        }
        if !d3d_state().vertex_buffers.borrow().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        let Some(iid) = crate::Ptr::<GUID>::new(riid).read(&ctx.memory) else {
            return DD::ERR_INVALIDPARAMS;
        };
        let out = if iid == IID_IUNKNOWN || iid == IID_IDIRECT3DVERTEXBUFFER7 {
            this
        } else {
            0
        };
        if crate::Ptr::<u32>::new(ppv)
            .write(&mut ctx.memory, out)
            .is_none()
        {
            return DD::ERR_INVALIDPARAMS;
        }
        if out == 0 {
            return DD::E_NOINTERFACE;
        }
        if let Some(vb) = d3d_state().vertex_buffers.borrow_mut().get_mut(&this) {
            vb.refs += 1;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        let mut buffers = d3d_state().vertex_buffers.borrow_mut();
        let Some(vb) = buffers.get_mut(&this) else {
            return 0;
        };
        vb.refs += 1;
        vb.refs
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let (remaining, data) = {
            let mut buffers = d3d_state().vertex_buffers.borrow_mut();
            let Some(vb) = buffers.get_mut(&this) else {
                return 0;
            };
            vb.refs = vb.refs.saturating_sub(1);
            let remaining = vb.refs;
            let data = if remaining == 0 { Some(vb.data) } else { None };
            if remaining == 0 {
                buffers.remove(&this);
            }
            (remaining, data)
        };
        if remaining == 0 {
            if let Some(data) = data {
                kernel32::lock().process_heap.free(&mut ctx.memory, data);
            }
            kernel32::lock().process_heap.free(&mut ctx.memory, this);
        }
        remaining
    }

    #[win32_derive::dllexport]
    pub fn Lock(ctx: &mut Context, this: u32, _dwFlags: u32, lplpData: u32, lpdwSize: u32) -> DD {
        let buffers = d3d_state().vertex_buffers.borrow();
        let Some(vb) = buffers.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if lplpData != 0 && !crate::ddraw::ddraw::guest_range(ctx, lplpData, 4) {
            return DD::ERR_INVALIDPARAMS;
        }
        if lpdwSize != 0 && !crate::ddraw::ddraw::guest_range(ctx, lpdwSize, 4) {
            return DD::ERR_INVALIDPARAMS;
        }
        if lplpData != 0 {
            ctx.memory.write::<u32>(lplpData, vb.data);
        }
        if lpdwSize != 0 {
            ctx.memory.write::<u32>(lpdwSize, vb.data_len);
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn Unlock(_ctx: &mut Context, this: u32) -> DD {
        if !d3d_state().vertex_buffers.borrow().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn ProcessVertices(
        _ctx: &mut Context,
        this: u32,
        _dwVertexOp: u32,
        _dwDestIndex: u32,
        _dwCount: u32,
        _lpSrcBuffer: u32,
        _dwSrcIndex: u32,
        _lpD3DDevice: u32,
        _dwFlags: u32,
    ) -> DD {
        if !d3d_state().vertex_buffers.borrow().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn ProcessVerticesStrided(
        _ctx: &mut Context,
        this: u32,
        _lpVertexArray: u32,
        _dwDestIndex: u32,
        _dwCount: u32,
        _lpD3DDevice: u32,
        _dwFlags: u32,
    ) -> DD {
        if !d3d_state().vertex_buffers.borrow().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn GetVertexBufferDesc(ctx: &mut Context, this: u32, lpVBD: u32) -> DD {
        if !crate::ddraw::ddraw::guest_range(
            ctx,
            lpVBD,
            std::mem::size_of::<D3DVERTEXBUFFERDESC>() as u32,
        ) {
            return DD::ERR_INVALIDPARAMS;
        }
        let buffers = d3d_state().vertex_buffers.borrow();
        let Some(vb) = buffers.get(&this) else {
            return DD::ERR_INVALIDPARAMS;
        };
        ctx.memory.write(lpVBD, vb.desc);
        DD::OK
    }

    #[win32_derive::dllexport]
    pub fn Optimize(_ctx: &mut Context, this: u32, _lpD3DDevice: u32, _dwFlags: u32) -> DD {
        if !d3d_state().vertex_buffers.borrow().contains_key(&this) {
            return DD::ERR_INVALIDPARAMS;
        }
        DD::OK
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context, heap: &mut Heap) -> Option<u32> {
        if unsafe { VTABLE } == 0 {
            return None;
        }
        let addr = heap.try_alloc(&mut ctx.memory, 4)?;
        ctx.memory.write(addr, unsafe { VTABLE });
        Some(addr)
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
struct RhwVertex {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
    diffuse: u32,
    specular: u32,
    u: f32,
    v: f32,
    u_w: f32,
    v_w: f32,
}

/// One vertex record fetched as a single slice — one bounds check per
/// vertex instead of per field. Offsets beyond the slice fall back to
/// `Memory::read` so an out-of-range field still logs.
#[derive(Clone, Copy)]
struct VRec<'m> {
    mem: &'m Memory<'m>,
    addr: u32,
    buf: Option<&'m [u8]>,
}

impl<'m> VRec<'m> {
    fn new(mem: &'m Memory<'m>, addr: u32, len: u32) -> Self {
        let s = addr as usize;
        VRec {
            mem,
            addr,
            buf: mem.bytes.get(s..s + len as usize),
        }
    }
    #[inline]
    fn f(&self, o: u32) -> f32 {
        match self.buf.and_then(|b| b.get(o as usize..o as usize + 4)) {
            Some(s) => f32::from_le_bytes(s.try_into().unwrap()),
            None => self.mem.read::<f32>(self.addr + o),
        }
    }
    #[inline]
    fn d(&self, o: u32) -> u32 {
        match self.buf.and_then(|b| b.get(o as usize..o as usize + 4)) {
            Some(s) => u32::from_le_bytes(s.try_into().unwrap()),
            None => self.mem.read::<u32>(self.addr + o),
        }
    }
}

fn read_vertex(rec: VRec) -> RhwVertex {
    let x = rec.f(0);
    let y = rec.f(4);
    let z = rec.f(8);
    let w = rec.f(12);
    let u = rec.f(24);
    let v = rec.f(28);
    let (u_w, v_w) = if w != 0.0 { (u * w, v * w) } else { (u, v) };
    RhwVertex {
        x,
        y,
        z,
        w,
        diffuse: rec.d(16),
        specular: rec.d(20),
        u,
        v,
        u_w,
        v_w,
    }
}

/// FVF layouts the transform path can feed: untransformed `D3DFVF_XYZ`
/// position (no RHW/W or blend weights). The game lights vertices
/// itself and supplies DIFFUSE/SPECULAR, so normals are ignored and
/// only the transform pipeline runs.
fn fvf_transformable(fvf: u32) -> bool {
    fvf & 0x400E == 0x002
}

/// Byte offsets of the optional FVF fields after the 12-byte XYZ:
/// (diffuse, specular, tex0) in D3DFVF field order — normal and psize
/// are skipped since this path needs neither.
fn fvf_offsets(fvf: u32) -> (u32, u32, u32) {
    let mut o = 12u32;
    if fvf & 0x1000 != 0 || fvf & 0x8000 != 0 {
        o += 4; // D3DFVF_LASTBETA_*
    }
    if fvf & 0x010 != 0 {
        o += 12; // D3DFVF_NORMAL
    }
    if fvf & 0x020 != 0 {
        o += 4; // D3DFVF_PSIZE
    }
    let diff = o;
    if fvf & 0x040 != 0 {
        o += 4;
    }
    let spec = o;
    if fvf & 0x080 != 0 {
        o += 4;
    }
    (diff, spec, o)
}

/// Vertex in homogeneous clip space carrying its untransformed
/// attributes, so a primitive can be clipped before projection.
#[derive(Clone, Copy)]
struct ClipVertex {
    cx: f32,
    cy: f32,
    cz: f32,
    cw: f32,
    diffuse: u32,
    specular: u32,
    u: f32,
    v: f32,
}

impl ClipVertex {
    const ZERO: Self = Self {
        cx: 0.0,
        cy: 0.0,
        cz: 0.0,
        cw: 0.0,
        diffuse: 0,
        specular: 0,
        u: 0.0,
        v: 0.0,
    };
}

/// Read an untransformed vertex and multiply it through the device's
/// world*view*projection matrix into clip space.
fn read_clip_vertex(rec: VRec, fvf: u32, mvp: &[f32; 16], offs: (u32, u32, u32)) -> ClipVertex {
    let x = rec.f(0);
    let y = rec.f(4);
    let z = rec.f(8);
    // D3D row-vector convention: clip = v * mvp.
    let (doff, soff, toff) = offs;
    ClipVertex {
        cx: x * mvp[0] + y * mvp[4] + z * mvp[8] + mvp[12],
        cy: x * mvp[1] + y * mvp[5] + z * mvp[9] + mvp[13],
        cz: x * mvp[2] + y * mvp[6] + z * mvp[10] + mvp[14],
        cw: x * mvp[3] + y * mvp[7] + z * mvp[11] + mvp[15],
        diffuse: if fvf & 0x040 != 0 {
            rec.d(doff)
        } else {
            0xffff_ffff
        },
        specular: if fvf & 0x080 != 0 { rec.d(soff) } else { 0 },
        u: rec.f(toff),
        v: rec.f(toff + 4),
    }
}

/// Project a clip-space vertex through the viewport into RHW form.
/// `None` when the vertex is on or behind the eye plane.
fn project_clip(v: &ClipVertex, vp: &(f32, f32, f32, f32, f32, f32, bool)) -> Option<RhwVertex> {
    if v.cw <= 1e-6 {
        return None;
    }
    let (vx, vy, vw, vh, vz0, vz1, flip_y) = *vp;
    let inv = 1.0 / v.cw;
    Some(RhwVertex {
        x: vx + (v.cx * inv + 1.0) * vw * 0.5,
        y: vy
            + (if flip_y {
                1.0 - v.cy * inv
            } else {
                v.cy * inv + 1.0
            }) * vh
                * 0.5,
        z: vz0 + v.cz * inv * (vz1 - vz0),
        w: inv,
        diffuse: v.diffuse,
        specular: v.specular,
        u: v.u,
        v: v.v,
        u_w: v.u * inv,
        v_w: v.v * inv,
    })
}

/// A light parsed out of a stored `D3DLIGHT7` blob. Position and
/// direction are transformed to view space once per draw; colors keep
/// their three color channels (the fourth, unused by the lighting
/// model, is dropped).
#[derive(Default, Clone, Copy, PartialEq)]
struct LitLight {
    kind: u32,
    diffuse: [f32; 3],
    specular: [f32; 3],
    ambient: [f32; 3],
    position: [f32; 3],
    /// Normalized light direction — the spot axis for spots, and the
    /// vector the directional case negates toward the vertex.
    direction: [f32; 3],
    /// No specular channel product can be nonzero (either side black),
    /// so lit_vertex skips the half-vector and powf entirely.
    spec_dead: bool,
    range: f32,
    falloff: f32,
    attenuation: [f32; 3],
    /// Spot cone cosines: cos(theta/2), cos(phi/2).
    ct: f32,
    cp: f32,
}

/// Lighting inputs resolved once per draw when `D3DRS_LIGHTING` is on
/// and the vertex format carries normals: the material, the scene
/// ambient color, every enabled light in view space, and the
/// world*view matrix that moves vertices into the same space. D3D
/// cannot light a vertex without a normal — MM2's lit normal-less
/// draws carry baked vertex color that must pass through untouched.
/// The light list is a fixed array — MM2 enables at most three — so a
/// hot-path draw does not allocate per call.
#[derive(Default, Clone, PartialEq)]
struct Lighting {
    ambient: [f32; 4],
    material: D3DMATERIAL7,
    /// material.power clamped >= 0, resolved once per draw.
    power: f32,
    lights: [LitLight; MAX_LIGHTS],
    nlights: usize,
    wv: [f32; 16],
    local_viewer: bool,
}

/// Enough room for the three lights MM2 uses (and a few more without
/// ever falling back to an allocation).
const MAX_LIGHTS: usize = 8;

fn unpack_argb(c: u32) -> [f32; 4] {
    [
        ((c >> 24) & 0xff) as f32 / 255.0,
        ((c >> 16) & 0xff) as f32 / 255.0,
        ((c >> 8) & 0xff) as f32 / 255.0,
        (c & 0xff) as f32 / 255.0,
    ]
}

fn pack_argb(c: [f32; 4]) -> u32 {
    let mut out = 0u32;
    for (i, v) in c.iter().enumerate() {
        out |= ((v.clamp(0.0, 1.0) * 255.0) as u32) << ((3 - i) * 8);
    }
    out
}

fn xform_point(m: &[f32; 16], v: [f32; 3]) -> [f32; 3] {
    [
        v[0] * m[0] + v[1] * m[4] + v[2] * m[8] + m[12],
        v[0] * m[1] + v[1] * m[5] + v[2] * m[9] + m[13],
        v[0] * m[2] + v[1] * m[6] + v[2] * m[10] + m[14],
    ]
}

fn xform_dir(m: &[f32; 16], v: [f32; 3]) -> [f32; 3] {
    [
        v[0] * m[0] + v[1] * m[4] + v[2] * m[8],
        v[0] * m[1] + v[1] * m[5] + v[2] * m[9],
        v[0] * m[2] + v[1] * m[6] + v[2] * m[10],
    ]
}

fn parse_light(raw: &[u8; D3DLIGHT7_SIZE]) -> LitLight {
    let f = |o: usize| f32::from_le_bytes(raw[o..o + 4].try_into().unwrap());
    let rgb = |o: usize| [f(o), f(o + 4), f(o + 8)];
    LitLight {
        kind: u32::from_le_bytes(raw[0..4].try_into().unwrap()),
        diffuse: rgb(4),
        specular: rgb(20),
        ambient: rgb(36),
        position: [f(52), f(56), f(60)],
        direction: [f(64), f(68), f(72)],
        spec_dead: false,
        range: f(76),
        falloff: f(80),
        attenuation: [f(84), f(88), f(92)],
        // Spot cone cosines, derived here so lit_vertex never
        // recomputes them per vertex.
        ct: (f(96) * 0.5).cos(),
        cp: (f(100) * 0.5).cos(),
    }
}

/// Collect every enabled light, move its vectors into view space
/// through the device's VIEW transform, and bundle the material plus
/// the world*view matrix the per-vertex lighting pass works in.
fn build_lighting(device: &Device, ambient_argb: u32, local_viewer: bool) -> Lighting {
    let mut ident = [0.0f32; 16];
    for i in 0..4 {
        ident[i * 4 + i] = 1.0;
    }
    let view = device.transforms.get(&2).copied().unwrap_or(ident);
    let world = device.transforms.get(&256).copied().unwrap_or(ident);
    let material = device.material.unwrap_or_default();
    let mut lights = [LitLight::default(); MAX_LIGHTS];
    let mut nlights = 0;
    for (idx, _) in device.lights_enabled.iter().filter(|&(_, on)| *on) {
        if nlights >= MAX_LIGHTS {
            break;
        }
        let Some(raw) = device.lights.get(idx) else {
            continue;
        };
        let mut l = parse_light(raw);
        l.position = xform_point(&view, l.position);
        // Normalize once per draw: the directional case negates this
        // (-vec_norm(d) == vec_norm(-d) bit-identically, including the
        // zero vector) and the spot case uses it as the cone axis.
        l.direction = vec_norm(xform_dir(&view, l.direction));
        // A specular channel contributes only when both sides are
        // nonzero; if every product is zero (or underflows to zero)
        // the half-vector/powf work provably adds nothing.
        l.spec_dead = !(0..3).any(|i| l.specular[i] * material.specular[i] != 0.0);
        lights[nlights] = l;
        nlights += 1;
    }
    Lighting {
        ambient: unpack_argb(ambient_argb),
        material,
        power: material.power.max(0.0),
        lights,
        nlights,
        wv: mat_mul(world, view),
        local_viewer,
    }
}

fn vec_dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn vec_norm(v: [f32; 3]) -> [f32; 3] {
    let len = vec_dot(v, v).sqrt();
    if len <= 1e-12 {
        return [0.0, 0.0, 0.0];
    }
    [v[0] / len, v[1] / len, v[2] / len]
}

/// D3D7 fixed-function lighting in view space:
/// `Dv = E + Am*As + Σ Att*Spot*(Al*Am + Dl*Dm*max(0,N·L))` and
/// `Sv = Σ Att*Spot*Sl*Sm*max(0,N·H)^P`. Returns the (diffuse, specular)
/// vertex colors packed ARGB.
fn lit_vertex(n_view: [f32; 3], p_view: [f32; 3], l: &Lighting) -> (u32, u32) {
    let m = &l.material;
    let view_dir = if l.local_viewer {
        vec_norm([-p_view[0], -p_view[1], -p_view[2]])
    } else {
        [0.0, 0.0, 1.0]
    };
    let mut d = [
        m.emissive[0] + m.ambient[0] * l.ambient[1],
        m.emissive[1] + m.ambient[1] * l.ambient[2],
        m.emissive[2] + m.ambient[2] * l.ambient[3],
    ];
    let mut s = [0.0f32; 3];
    for light in &l.lights[..l.nlights] {
        // Direction toward the light and the attenuation/spot factors.
        // `direction` was normalized at build time, so the directional
        // case is a bare negation.
        let (lv, mut att) = if light.kind == 3 {
            // D3DLIGHT_DIRECTIONAL: the negated, normalized direction.
            (
                [
                    -light.direction[0],
                    -light.direction[1],
                    -light.direction[2],
                ],
                1.0f32,
            )
        } else {
            let to = [
                light.position[0] - p_view[0],
                light.position[1] - p_view[1],
                light.position[2] - p_view[2],
            ];
            let dist = vec_dot(to, to).sqrt();
            if light.range > 0.0 && dist > light.range {
                continue;
            }
            let a = light.attenuation;
            (
                vec_norm(to),
                1.0 / (a[0] + a[1] * dist + a[2] * dist * dist).max(1e-6),
            )
        };
        // Spotlight cone: rho is the cosine between the light direction
        // and the direction from the light to the vertex; ct/cp are the
        // precomputed inner/outer cone cosines.
        let mut spot = 1.0f32;
        if light.kind == 2 {
            let rho = -vec_dot(lv, light.direction);
            if rho <= light.cp {
                continue;
            }
            spot = if rho >= light.ct {
                1.0
            } else {
                let x = (rho - light.cp) / (light.ct - light.cp).max(1e-6);
                if light.falloff == 0.0 {
                    1.0
                } else if light.falloff == 1.0 {
                    x
                } else if light.falloff == 2.0 {
                    x * x
                } else {
                    x.powf(light.falloff)
                }
            };
        }
        att *= spot;
        let ndl = vec_dot(n_view, lv).max(0.0);
        for (i, d_ch) in d.iter_mut().enumerate() {
            *d_ch +=
                att * (light.ambient[i] * m.ambient[i] + light.diffuse[i] * m.diffuse[i] * ndl);
        }
        if light.spec_dead {
            continue;
        }
        // power 0 makes ndh^0 == 1 for every ndh (including 0^0), so
        // the half-vector never needs computing; powers 1 and 2 are
        // exact multiplies, anything else takes libm powf.
        let ndh = if l.power == 0.0 {
            1.0
        } else {
            let h = vec_norm([
                lv[0] + view_dir[0],
                lv[1] + view_dir[1],
                lv[2] + view_dir[2],
            ]);
            let c = vec_dot(n_view, h).max(0.0);
            if l.power == 1.0 {
                c
            } else if l.power == 2.0 {
                c * c
            } else {
                c.powf(l.power)
            }
        };
        for (i, s_ch) in s.iter_mut().enumerate() {
            *s_ch += att * light.specular[i] * m.specular[i] * ndh;
        }
    }
    (
        pack_argb([m.diffuse[3], d[0], d[1], d[2]]),
        pack_argb([0.0, s[0], s[1], s[2]]),
    )
}

/// Recompute a clip vertex's colors under the fixed-function lighting
/// model. The vertex normal (at the FVF offset after position and the
/// optional last-beta field) and position move to view space through
/// `wv`; the result replaces the vertex's diffuse and specular colors.
fn light_vertex(rec: VRec, noff: u32, l: &Lighting, cv: &mut ClipVertex) {
    let n = [rec.f(noff), rec.f(noff + 4), rec.f(noff + 8)];
    let p = [rec.f(0), rec.f(4), rec.f(8)];
    let n_view = vec_norm(xform_dir(&l.wv, n));
    let p_view = xform_point(&l.wv, p);
    let (diffuse, specular) = lit_vertex(n_view, p_view, l);
    cv.diffuse = diffuse;
    cv.specular = specular;
}

fn lerp_color(a: u32, b: u32, t: f32) -> u32 {
    let mut out = 0u32;
    for shift in [24u32, 16, 8, 0] {
        let ca = ((a >> shift) & 0xff) as f32;
        let cb = ((b >> shift) & 0xff) as f32;
        out |= ((ca + (cb - ca) * t) as u32).min(255) << shift;
    }
    out
}

/// Fixed-capacity clip polygon — a triangle clipped by two planes yields
/// at most five vertices, so a small stack buffer replaces the per-tri
/// Vec churn the hot enqueue path used to pay.
const CLIP_POLY_CAP: usize = 8;

struct ClipPoly {
    v: [ClipVertex; CLIP_POLY_CAP],
    n: usize,
}

impl ClipPoly {
    fn from_slice(s: &[ClipVertex]) -> Self {
        let mut p = ClipPoly {
            v: [ClipVertex::ZERO; CLIP_POLY_CAP],
            n: 0,
        };
        p.v[..s.len()].copy_from_slice(s);
        p.n = s.len();
        p
    }
    #[inline]
    fn push(&mut self, c: ClipVertex) {
        self.v[self.n] = c;
        self.n += 1;
    }
    fn len(&self) -> usize {
        self.n
    }
    fn is_empty(&self) -> bool {
        self.n == 0
    }
    #[cfg(test)]
    fn iter(&self) -> std::slice::Iter<'_, ClipVertex> {
        self.v[..self.n].iter()
    }
}

impl std::ops::Index<usize> for ClipPoly {
    type Output = ClipVertex;
    fn index(&self, i: usize) -> &ClipVertex {
        &self.v[i]
    }
}

fn lerp_clip(a: &ClipVertex, b: &ClipVertex, t: f32) -> ClipVertex {
    let l = |x: f32, y: f32| x + (y - x) * t;
    ClipVertex {
        cx: l(a.cx, b.cx),
        cy: l(a.cy, b.cy),
        cz: l(a.cz, b.cz),
        cw: l(a.cw, b.cw),
        diffuse: lerp_color(a.diffuse, b.diffuse, t),
        specular: lerp_color(a.specular, b.specular, t),
        u: l(a.u, b.u),
        v: l(a.v, b.v),
    }
}

/// Clip a clip-space polygon against the near plane (Sutherland-Hodgman).
/// D3D's clip volume is 0 <= z <= w with w > 0; both planes are clipped —
/// w <= EPS puts a vertex on or behind the eye and z < 0 behind the near
/// plane, and projecting either unclipped produces inverted or unbounded
/// screen coordinates (sky domes lose whole triangles, near sprites
/// explode into screen-covering slivers).
fn clip_poly_near(poly: &[ClipVertex]) -> ClipPoly {
    let planes: [fn(&ClipVertex) -> f32; 2] = [|v: &ClipVertex| v.cw - 1e-6, |v: &ClipVertex| v.cz];
    let mut out = ClipPoly::from_slice(poly);
    // Most triangles land fully in front of both near planes — skip the
    // second scratch buffer and the plane passes entirely.
    if poly.iter().all(|v| v.cw >= 1e-6 && v.cz >= 0.0) {
        return out;
    }
    let mut next = ClipPoly {
        v: [ClipVertex::ZERO; CLIP_POLY_CAP],
        n: 0,
    };
    for dist in planes {
        next.n = 0;
        for i in 0..out.len() {
            let cur = out[i];
            let prev = out[(i + out.len() - 1) % out.len()];
            let (dc, dp) = (dist(&cur), dist(&prev));
            if dc >= 0.0 {
                if dp < 0.0 {
                    next.push(lerp_clip(&prev, &cur, dp / (dp - dc)));
                }
                next.push(cur);
            } else if dp >= 0.0 {
                next.push(lerp_clip(&prev, &cur, dp / (dp - dc)));
            }
        }
        std::mem::swap(&mut out, &mut next);
        if out.is_empty() {
            break;
        }
    }
    out
}

/// Clip a clip-space segment's parameter range against the same near
/// planes, returning the clipped endpoints or `None` when fully outside.
fn clip_seg_near(a: &ClipVertex, b: &ClipVertex) -> Option<(ClipVertex, ClipVertex)> {
    let planes: [fn(&ClipVertex) -> f32; 2] = [|v: &ClipVertex| v.cw - 1e-6, |v: &ClipVertex| v.cz];
    let mut t0 = 0.0f32;
    let mut t1 = 1.0f32;
    for dist in planes {
        let (da, db) = (dist(a), dist(b));
        if da < 0.0 && db < 0.0 {
            return None;
        }
        if da < 0.0 {
            t0 = t0.max(da / (da - db));
        } else if db < 0.0 {
            t1 = t1.min(da / (da - db));
        }
    }
    if t0 >= t1 {
        return None;
    }
    Some((lerp_clip(a, b, t0), lerp_clip(a, b, t1)))
}

// D3DRENDERSTATETYPE values the rasterizer acts on.
const D3DRENDERSTATE_ZENABLE: u32 = 7;
const D3DRENDERSTATE_ZWRITEENABLE: u32 = 14;
const D3DRENDERSTATE_ALPHATESTENABLE: u32 = 15;
const D3DRENDERSTATE_SRCBLEND: u32 = 19;
const D3DRENDERSTATE_DESTBLEND: u32 = 20;
const D3DRENDERSTATE_CULLMODE: u32 = 22;
const D3DRENDERSTATE_ZFUNC: u32 = 23;
const D3DRENDERSTATE_ALPHAREF: u32 = 24;
const D3DRENDERSTATE_ALPHAFUNC: u32 = 25;
const D3DRENDERSTATE_SHADEMODE: u32 = 9;
const D3DRENDERSTATE_ALPHABLENDENABLE: u32 = 27;
const D3DRENDERSTATE_FOGENABLE: u32 = 28;
const D3DRENDERSTATE_FOGCOLOR: u32 = 34;
const D3DRENDERSTATE_FOGSTART: u32 = 36;
const D3DRENDERSTATE_FOGEND: u32 = 37;
const D3DRENDERSTATE_FOGVERTEXMODE: u32 = 140;
const D3DCULL_CW: u32 = 2;
const D3DCULL_CCW: u32 = 3;
const D3DSHADE_FLAT: u32 = 1;
const D3DFOG_LINEAR: u32 = 3;

const HANDLED_RENDER_STATES: &[u32] = &[
    D3DRENDERSTATE_ZENABLE,
    D3DRENDERSTATE_ZWRITEENABLE,
    D3DRENDERSTATE_ALPHATESTENABLE,
    D3DRENDERSTATE_SRCBLEND,
    D3DRENDERSTATE_DESTBLEND,
    D3DRENDERSTATE_CULLMODE,
    D3DRENDERSTATE_ZFUNC,
    D3DRENDERSTATE_ALPHAREF,
    D3DRENDERSTATE_ALPHAFUNC,
    D3DRENDERSTATE_SHADEMODE,
    D3DRENDERSTATE_ALPHABLENDENABLE,
    D3DRENDERSTATE_FOGENABLE,
    D3DRENDERSTATE_FOGCOLOR,
    D3DRENDERSTATE_FOGSTART,
    D3DRENDERSTATE_FOGEND,
    D3DRENDERSTATE_FOGVERTEXMODE,
    // Legacy states that the modern SetTextureStageState filter/address path
    // has replaced; their default values match what the rasterizer already does.
    4,   // D3DRENDERSTATE_TEXTUREPERSPECTIVE
    137, // D3DRENDERSTATE_LIGHTING — read by the lit vertex path
    // Ambient feeds the D3D lighting pipeline, which never runs for the
    // pre-transformed, pre-lit D3DFVF_XYZRHW geometry this rasterizer draws.
    139, // D3DRENDERSTATE_AMBIENT
    // Folded into the final 565 quantization as an ordered Bayer dither.
    26, // D3DRENDERSTATE_DITHERENABLE
    // The rasterizer always clips primitives to the render target, which
    // matches the state's default; a game clearing it would still be safe.
    136, // D3DRENDERSTATE_CLIPPING
];

// States the rasterizer consults (filter/mip) or whose D3D7 defaults match the
// rasterizer's MODULATE/TEXTURE/DIFFUSE/Wrap behavior.
const HANDLED_TEXTURE_STAGE_STATES: &[u32] = &[
    1,  // D3DTSS_COLOROP
    2,  // D3DTSS_COLORARG1
    3,  // D3DTSS_COLORARG2
    4,  // D3DTSS_ALPHAOP
    5,  // D3DTSS_ALPHAARG1
    6,  // D3DTSS_ALPHAARG2
    11, // D3DTSS_TEXCOORDINDEX (texgen flags stored; FVF_TEX1 means index 0)
    13, // D3DTSS_ADDRESSU
    14, // D3DTSS_ADDRESSV
    16, // D3DTSS_MAGFILTER
    17, // D3DTSS_MINFILTER
    18, // D3DTSS_MIPFILTER
    24, // D3DTSS_TEXTURETRANSFORMFLAGS (applied via D3DTS_TEXTURE0)
];

/// The D3D7 default for each render state the rasterizer consults. Both
/// `GetRenderState` and the rasterizer read through this so a save/restore
/// of an unset state round-trips to the same value the device draws with.
fn default_render_state(state: u32) -> u32 {
    match state {
        // D3D7 defaults: cull CCW; z test on, writes on, less-or-equal.
        D3DRENDERSTATE_CULLMODE => D3DCULL_CCW,
        D3DRENDERSTATE_ZENABLE => 1,
        D3DRENDERSTATE_ZWRITEENABLE => 1,
        D3DRENDERSTATE_ZFUNC => 4, // D3DCMP_LESSEQUAL
        // No blending, src=ONE dst=ZERO.
        D3DRENDERSTATE_ALPHABLENDENABLE => 0,
        D3DRENDERSTATE_SRCBLEND => 2,  // D3DBLEND_ONE
        D3DRENDERSTATE_DESTBLEND => 1, // D3DBLEND_ZERO
        // Alpha test defaults: disabled, D3DCMP_ALWAYS, ref 0.
        D3DRENDERSTATE_ALPHATESTENABLE => 0,
        D3DRENDERSTATE_ALPHAFUNC => 8,
        D3DRENDERSTATE_ALPHAREF => 0,
        D3DRENDERSTATE_SHADEMODE => 2, // D3DSHADE_GOURAUD
        142 => 1,                      // D3DRENDERSTATE_LOCALVIEWER
        // D3DRENDERSTATE_TEXTUREFACTOR defaults to opaque white.
        160 => 0xffff_ffff,
        _ => 0,
    }
}

static WARNED_RENDER_STATES: LazyLock<Mutex<HashSet<u32>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));
static WARNED_TEXTURE_STAGE_STATES: LazyLock<Mutex<HashSet<(u32, u32)>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

fn warn_unhandled_render_state(dw_state: u32, dw_value: u32) {
    let mut warned = WARNED_RENDER_STATES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if warned.insert(dw_state) {
        log::warn!("unhandled D3DRENDERSTATE({dw_state}) = {dw_value}");
    }
}

fn warn_unhandled_texture_stage_state(dw_stage: u32, dw_state: u32, dw_value: u32) {
    let mut warned = WARNED_TEXTURE_STAGE_STATES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if warned.insert((dw_stage, dw_state)) {
        log::warn!("unhandled D3DTSS stage={dw_stage} state={dw_state} = {dw_value}");
    }
}

/// Pack a [0,1] depth into the z-buffer's masked bit field; a zero mask
/// means the depth value spans the whole element.
fn depth_to_field(z: f32, mask: u32) -> u32 {
    let mask = if mask == 0 { u32::MAX } else { mask };
    let shift = mask.trailing_zeros();
    let max = (mask >> shift) as f64;
    ((((z.clamp(0.0, 1.0) as f64) * max) as u64) << shift) as u32
}

/// Resolve a `Clear`'s pixel regions from its rect list and the device's
/// active viewport (as `Some((x1, y1, x2, y2))` pixel-space, or `None`
/// when unset). D3D7 scopes a clear to the viewport: no rect list covers
/// the whole viewport, and explicit rects are intersected with it. Empty
/// results mean the clear writes nothing.
fn clear_regions(
    rects: &[(i32, i32, i32, i32)],
    clip: Option<(i32, i32, i32, i32)>,
) -> Vec<(i32, i32, i32, i32)> {
    if rects.is_empty() {
        return vec![clip.unwrap_or((0, 0, i32::MAX, i32::MAX))];
    }
    rects
        .iter()
        .filter_map(|&(x1, y1, x2, y2)| {
            let r = match clip {
                Some(c) => (x1.max(c.0), y1.max(c.1), x2.min(c.2), y2.min(c.3)),
                None => (x1, y1, x2, y2),
            };
            (r.2 > r.0 && r.3 > r.1).then_some(r)
        })
        .collect()
}

/// Fill `surf` over `rects` (empty = whole surface) with `mode` — the
/// synchronous Clear path, used for rect lists and the serial raster.
/// Whole-surface fills split the pixel range across the band-worker
/// count only when the serial pass would take far longer than the
/// pool's wake+join latency.
fn clear_fill(
    ctx: &mut Context,
    surf: &std::rc::Rc<RefCell<crate::ddraw::Surface>>,
    rects: &[(i32, i32, i32, i32)],
    mode: FillMode,
) {
    let mut surf = surf.borrow_mut();
    let Some(addr) = surf.lock(&mut ctx.memory) else {
        return;
    };
    let bpp = surf.bytes_per_pixel;
    let stride = surf.width * bpp;
    let write_range = |ctx: &mut Context, at: u32, len: usize| {
        let start = at as usize;
        let Some(end) = start.checked_add(len) else {
            return;
        };
        let Some(buf) = ctx.memory.bytes.get_mut(start..end) else {
            return;
        };
        apply_fill(buf, mode);
    };
    if rects.is_empty() {
        let total = (surf.height * stride) as usize;
        let Some(end) = (addr as usize).checked_add(total) else {
            return;
        };
        let Some(buf) = ctx.memory.bytes.get_mut(addr as usize..end) else {
            return;
        };
        // A fill is a memset — ~40µs for a whole 640x480 surface.
        // Banding pays the pool's wake+join latency (~ms), so it
        // only wins when the serial pass would take far longer.
        let k = if total >= 16 * 1024 * 1024 {
            ENV_KNOBS.par_threads.clamp(1, MAX_BANDS)
        } else {
            1
        };
        if k <= 1 {
            apply_fill(buf, mode);
        } else {
            // Split on the element pitch so pattern phases line up.
            let per = (total.div_ceil(k) / (bpp as usize) * (bpp as usize)).max(bpp as usize);
            struct FillCtx {
                buf: *mut u8,
                total: usize,
                per: usize,
                mode: FillMode,
            }
            unsafe fn fill_band(ctx: usize, band: usize) {
                let c = unsafe { &*(ctx as *const FillCtx) };
                let start = band * c.per;
                if start < c.total {
                    let n = c.per.min(c.total - start);
                    // SAFETY: bands write disjoint chunks.
                    let chunk = unsafe { std::slice::from_raw_parts_mut(c.buf.add(start), n) };
                    apply_fill(chunk, c.mode);
                }
            }
            let fc = FillCtx {
                buf: buf.as_mut_ptr(),
                total,
                per,
                mode,
            };
            run_bands(fill_band, &fc as *const FillCtx as usize);
        }
        return;
    }
    for &(x1, y1, x2, y2) in rects {
        let left = x1.max(0).min(surf.width as i32) as u32;
        let right = x2.max(0).min(surf.width as i32) as u32;
        let top = y1.max(0).min(surf.height as i32) as u32;
        let bottom = y2.max(0).min(surf.height as i32) as u32;
        for y in top..bottom {
            write_range(
                ctx,
                addr + y * stride + left * bpp,
                (right.saturating_sub(left) * bpp) as usize,
            );
        }
    }
}

/// Fill `buf` with `pixel` repeated, widening the copy unit to ~16 bytes so
/// large surface clears don't run one element at a time.
fn fill_pattern(buf: &mut [u8], pixel: &[u8]) {
    let n = pixel.len();
    if n > 16 {
        for c in buf.chunks_exact_mut(n) {
            c.copy_from_slice(pixel);
        }
        return;
    }
    // Largest multiple of the element size that fits in 16 bytes.
    let w = n * (16 / n);
    let mut pattern = [0u8; 16];
    for i in (0..w).step_by(n) {
        pattern[i..i + n].copy_from_slice(pixel);
    }
    let mut chunks = buf.chunks_exact_mut(w);
    for c in &mut chunks {
        c.copy_from_slice(&pattern);
    }
    for c in chunks.into_remainder().chunks_exact_mut(n) {
        c.copy_from_slice(pixel);
    }
}

/// A shared byte-addressed view of guest memory for the rasterizer.
///
/// `AtomicU8` is layout-identical to `u8`, and `Ordering::Relaxed`
/// accesses compile to ordinary loads/stores, so this is a cheap way to
/// let several band workers and the guest thread share the same buffer.
/// The band partition keeps every write inside the worker's own
/// scanlines, so concurrent accesses never touch the same byte; the
/// unsafe cast is sound because the view never outlives a flush.
#[derive(Clone, Copy)]
struct PixMem<'a> {
    b: &'a [AtomicU8],
    /// The backing buffer is 2-aligned, so an even guest offset permits
    /// an aligned halfword access — one op instead of two byte ops.
    al2: bool,
}

impl<'a> PixMem<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        // SAFETY: AtomicU8 has the same size and alignment as u8, and the
        // deferred rasterizer's band split guarantees disjoint writes.
        let b = unsafe { &*(bytes as *const [u8] as *const [AtomicU8]) };
        Self {
            b,
            al2: b.as_ptr() as usize & 1 == 0,
        }
    }

    #[inline]
    fn rd16(&self, at: u32) -> Option<u16> {
        let s = self.b.get(at as usize..at as usize + 2)?;
        if self.al2 && at & 1 == 0 {
            // SAFETY: even offset into a 2-aligned base is an aligned u16;
            // workers never touch the same bytes concurrently.
            return Some(unsafe { (s.as_ptr() as *const u16).read() });
        }
        Some(s[0].load(Ordering::Relaxed) as u16 | (s[1].load(Ordering::Relaxed) as u16) << 8)
    }

    /// Read `n` bytes (1..=4) little-endian; out-of-range reads return
    /// zero, matching the rasterizer's clamped spans.
    #[inline]
    fn rd(&self, at: u32, n: u32) -> Option<u32> {
        let s = self.b.get(at as usize..at as usize + n as usize)?;
        if n == 2 && self.al2 && at & 1 == 0 {
            // SAFETY: see rd16.
            return Some(unsafe { (s.as_ptr() as *const u16).read() } as u32);
        }
        let mut v = 0u32;
        for (i, b) in s.iter().enumerate() {
            v |= (b.load(Ordering::Relaxed) as u32) << (i * 8);
        }
        Some(v)
    }

    /// Write the low `n` bytes (1..=4) of `v` little-endian.
    #[inline]
    fn wr(&self, at: u32, n: u32, v: u32) {
        let Some(s) = self.b.get(at as usize..at as usize + n as usize) else {
            return;
        };
        if n == 2 && self.al2 && at & 1 == 0 {
            // SAFETY: see rd16; the row split keeps this write disjoint
            // from every other worker's bytes.
            unsafe {
                (s.as_ptr() as *mut u16).write(v as u16);
            }
            return;
        }
        for (i, b) in s.iter().enumerate() {
            b.store((v >> (i * 8)) as u8, Ordering::Relaxed);
        }
    }

    /// Read the four consecutive u16 lanes at `at`; `None` when the
    /// 8-byte window is out of range (callers fall back to per-lane
    /// reads, which return zero per out-of-range lane).
    #[inline]
    fn rd16x4(&self, at: u32) -> Option<[u16; 4]> {
        let s = self.b.get(at as usize..at as usize + 8)?;
        // SAFETY: a read needs no synchronization; see rd16.
        Some(unsafe { (s.as_ptr() as *const [u16; 4]).read_unaligned() })
    }

    /// Write four consecutive u16 lanes; `false` when the 8-byte window
    /// is out of range (callers fall back to per-lane writes, which drop
    /// each out-of-range lane like `wr`).
    #[inline]
    fn wr16x4(&self, at: u32, v: [u16; 4]) -> bool {
        let Some(s) = self.b.get(at as usize..at as usize + 8) else {
            return false;
        };
        // SAFETY: see wr; the band split keeps each row single-writer.
        unsafe {
            (s.as_ptr() as *mut [u16; 4]).write_unaligned(v);
        }
        true
    }

    /// Run `f` on `n` writable bytes starting at `at`. Used by queued
    /// uniform fills, whose class-partitioned rows stay single-writer.
    #[inline]
    fn wr_range(&self, at: u32, n: usize, f: impl FnOnce(&mut [u8])) {
        let Some(s) = self.b.get(at as usize..at as usize + n) else {
            return;
        };
        // SAFETY: AtomicU8 is layout-identical to u8, and the class
        // split gives the claiming worker exclusive access to this range.
        f(unsafe { std::slice::from_raw_parts_mut(s.as_ptr() as *mut u8, s.len()) });
    }
}

/// Read a depth element of `bpp` bytes (1..=4) as a little-endian u32.
/// Out-of-range reads return zero, matching the rasterizer's clamped spans.
fn depth_read(m: PixMem, addr: u32, bpp: u32) -> u32 {
    m.rd(addr, bpp).unwrap_or(0)
}

/// Write the low `bpp` bytes (1..=4) of a depth element little-endian.
fn depth_write(m: PixMem, addr: u32, bpp: u32, v: u32) {
    m.wr(addr, bpp, v);
}

fn z_passes(zfunc: u32, new: u32, cur: u32) -> bool {
    match zfunc {
        1 => false,      // D3DCMP_NEVER
        2 => new < cur,  // D3DCMP_LESS
        3 => new == cur, // D3DCMP_EQUAL
        4 => new <= cur, // D3DCMP_LESSEQUAL
        5 => new > cur,  // D3DCMP_GREATER
        6 => new != cur, // D3DCMP_NOTEQUAL
        7 => new >= cur, // D3DCMP_GREATEREQUAL
        _ => true,       // D3DCMP_ALWAYS
    }
}

/// D3DBLEND factor applied per channel; s/d are the source and destination
/// channel values in 0..1, sa/da the source and destination alpha in 0..1.
fn blend_factor(blend: u32, s: f32, d: f32, sa: f32, da: f32) -> f32 {
    match blend {
        1 => 0.0,               // D3DBLEND_ZERO
        2 => 1.0,               // D3DBLEND_ONE
        3 => s,                 // D3DBLEND_SRCCOLOR
        4 => 1.0 - s,           // D3DBLEND_INVSRCCOLOR
        5 => sa,                // D3DBLEND_SRCALPHA
        6 => 1.0 - sa,          // D3DBLEND_INVSRCALPHA
        7 => da,                // D3DBLEND_DESTALPHA
        8 => 1.0 - da,          // D3DBLEND_INVDESTALPHA
        9 => d,                 // D3DBLEND_DESTCOLOR
        10 => 1.0 - d,          // D3DBLEND_INVDESTCOLOR
        11 => sa.min(1.0 - sa), // D3DBLEND_SRCALPHASAT
        _ => 1.0,
    }
}

/// Blend `src` onto `dst`, both RGB565. `sa` is the interpolated source
/// alpha in 0..255; a 565 render target carries no alpha so da is 1.
fn blend_565(dst: u16, src: u16, sa: f32, sblend: u32, dblend: u32) -> u16 {
    // SRCALPHA/INVSRCALPHA is the only pair MM2 programs — collapse the
    // factor dispatch to an integer lerp per channel:
    // (s*sa + d*(255-sa) + 128) >> 8. The interpolated alpha is integral
    // in 0..=255 and sa+inv == 255 keeps the result <= the channel max,
    // so no clamp is needed. Matches the NEON u16 lanes bit-for-bit.
    if sblend == 5 && dblend == 6 {
        let sa = sa as u32;
        let inv = 255 - sa;
        let mut out = 0u16;
        let mut shift = 0;
        for bits in [5u32, 6, 5] {
            let m = (1u16 << bits) - 1;
            let s = ((src >> shift) & m) as u32;
            let d = ((dst >> shift) & m) as u32;
            out |= (((s * sa + d * inv + 128) >> 8) as u16) << shift;
            shift += bits;
        }
        return out;
    }
    if sblend == 2 && dblend == 2 {
        // ONE/ONE: saturating add per channel.
        let mut out = 0u16;
        let mut shift = 0;
        for bits in [5u32, 6, 5] {
            let m = (1u16 << bits) - 1;
            let s = (src >> shift) & m;
            let d = (dst >> shift) & m;
            out |= (s + d).min(m) << shift;
            shift += bits;
        }
        return out;
    }
    let sa = sa / 255.0;
    let da = 1.0;
    let mut out = 0u16;
    let mut shift = 0;
    for (bits, max) in [(5u32, 31.0f32), (6, 63.0), (5, 31.0)] {
        let s = ((src >> shift) & ((1 << bits) - 1)) as f32 / max;
        let d = ((dst >> shift) & ((1 << bits) - 1)) as f32 / max;
        let v = s * blend_factor(sblend, s, d, sa, da) + d * blend_factor(dblend, s, d, sa, da);
        out |= ((v.clamp(0.0, 1.0) * max) as u16) << shift;
        shift += bits;
    }
    out
}

// Texture pixel formats the rasterizer decodes, classified from the
// surface's DDPIXELFORMAT channel masks.
const TEXFMT_RGB565: u8 = 0;
const TEXFMT_A1R5G5B5: u8 = 1;
const TEXFMT_A4R4G4B4: u8 = 2;
/// Any other 16bpp layout (e.g. X1R5G5B5); still decoded as 565 but
/// reported once so a misclassified texture is diagnosable.
const TEXFMT_OTHER: u8 = 3;

/// Decoded 8-bit RGBA for every 16bpp texel word per TEXFMT_*, packed
/// 0xAABBGGRR. A per-tap lookup replaces the per-format channel
/// expansion the inlined matcher otherwise speculates through;
/// TEXFMT_OTHER shares the opaque-565 table. Heap-built so first use
/// does not transiently place a megabyte on the caller's stack.
static TEXEL_DECODE: LazyLock<Vec<u32>> = LazyLock::new(|| {
    let mut t = Vec::with_capacity(4 * 0x10000);
    for f in 0..4u8 {
        let fmt = if f == TEXFMT_OTHER { TEXFMT_RGB565 } else { f };
        for p in 0..0x10000u32 {
            let (r, g, b, a) = decode_texel_scalar(p as u16, fmt);
            t.push((a as u32) << 24 | (b as u32) << 16 | (g as u32) << 8 | r as u32);
        }
    }
    t
});

/// Decode one raw texture word to 8-bit (r, g, b, a).
#[inline(always)]
fn decode_texel(p: u16, fmt: u8) -> (u8, u8, u8, u8) {
    let v = TEXEL_DECODE[((fmt as usize) & 3) << 16 | p as usize];
    (v as u8, (v >> 8) as u8, (v >> 16) as u8, (v >> 24) as u8)
}

fn decode_texel_scalar(p: u16, fmt: u8) -> (u8, u8, u8, u8) {
    match fmt {
        // A1R5G5B5: 1-bit alpha, 5/5/5 color.
        TEXFMT_A1R5G5B5 => (
            ((((p >> 10) & 0x1f) << 3) | ((p >> 10) & 0x1f) >> 2) as u8,
            ((((p >> 5) & 0x1f) << 3) | ((p >> 5) & 0x1f) >> 2) as u8,
            (((p & 0x1f) << 3) | (p & 0x1f) >> 2) as u8,
            if p & 0x8000 != 0 { 255 } else { 0 },
        ),
        // A4R4G4B4: 4-bit channels expanded to 8.
        TEXFMT_A4R4G4B4 => (
            (((p >> 8) & 0xf) * 17) as u8,
            (((p >> 4) & 0xf) * 17) as u8,
            ((p & 0xf) * 17) as u8,
            (((p >> 12) & 0xf) * 17) as u8,
        ),
        // RGB565 (and any unrecognized mask, treated as opaque 565).
        _ => (
            ((((p >> 11) & 0x1f) << 3) | ((p >> 11) & 0x1f) >> 2) as u8,
            ((((p >> 5) & 0x3f) << 2) | ((p >> 5) & 0x3f) >> 4) as u8,
            (((p & 0x1f) << 3) | (p & 0x1f) >> 2) as u8,
            255,
        ),
    }
}

fn pack_565(r: u8, g: u8, b: u8) -> u16 {
    ((r as u16 >> 3) << 11) | ((g as u16 >> 2) << 5) | (b as u16 >> 3)
}

/// Ordered 4x4 Bayer dither folded into the 565 quantization, applied when
/// D3DRENDERSTATE_DITHERENABLE is set. The threshold adds up to half a
/// quantization step per channel (4 for r/b, 2 for g).
fn dither_565(r: u8, g: u8, b: u8, x: i32, y: i32) -> u16 {
    const BAYER: [[u16; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let t = BAYER[(y & 3) as usize][(x & 3) as usize];
    let r5 = ((r as u16 + t / 2) >> 3).min(31);
    let g6 = ((g as u16 + t / 4) >> 2).min(63);
    let b5 = ((b as u16 + t / 2) >> 3).min(31);
    (r5 << 11) | (g6 << 5) | b5
}

/// Apply the D3DTS_TEXTURE0 transform to a vertex's texture coordinates
/// (D3DTSS_TEXTURETRANSFORMFLAGS). The 2D FVF coordinate is extended to
/// (u, v, 0, 1), multiplied through the 4x4 matrix in the D3D row-vector
/// convention, and the first two output components replace u, v.
fn transform_texcoords(v: &mut RhwVertex, m: &[f32; 16]) {
    let (u0, v0) = (v.u, v.v);
    let nu = u0 * m[0] + v0 * m[4] + m[12];
    let nv = u0 * m[1] + v0 * m[5] + m[13];
    v.u = nu;
    v.v = nv;
    v.u_w = nu * v.w;
    v.v_w = nv * v.w;
}

/// Map a texel index to the sampled one under a D3DTADDRESS_* mode:
/// WRAP repeats (default), MIRROR flips each period, CLAMP pins to the
/// edge texel. BORDER and MIRRORONCE fall back to WRAP, reported once.
/// Every handled mode is the identity on in-range indices, which the
/// inline fast path covers; only out-of-range taps call the remap.
#[inline(always)]
fn addr_index(t: i32, n: u32, mode: u32) -> u32 {
    if t >= 0 && (t as u32) < n && matches!(mode, 1..=3) {
        return t as u32;
    }
    addr_index_remapped(t, n, mode)
}

#[cold]
fn addr_index_remapped(t: i32, n: u32, mode: u32) -> u32 {
    match mode {
        3 => t.clamp(0, n as i32 - 1) as u32, // D3DTADDRESS_CLAMP
        2 => {
            // D3DTADDRESS_MIRROR: even periods sample forward, odd
            // periods reversed — index n-m lands on the mirror seam.
            if n.is_power_of_two() {
                let p = t >> n.trailing_zeros();
                let m = (t as u32) & (n - 1);
                return if p & 1 == 0 { m } else { (n - m).min(n - 1) };
            }
            let p = t.div_euclid(n as i32);
            let m = t.rem_euclid(n as i32) as u32;
            if p % 2 == 0 { m } else { (n - m).min(n - 1) }
        }
        1 => {
            if n.is_power_of_two() {
                return (t as u32) & (n - 1);
            }
            t.rem_euclid(n as i32) as u32 // D3DTADDRESS_WRAP
        }
        _ => {
            // Warn-once via a mode bitmask — no lock on the hot path.
            static WARNED: AtomicU64 = AtomicU64::new(0);
            if mode < 64 && WARNED.fetch_or(1 << mode, Ordering::Relaxed) & (1 << mode) == 0 {
                log::warn!("unhandled D3DTADDRESS mode {mode} - treated as WRAP");
            }
            if n.is_power_of_two() {
                return (t as u32) & (n - 1);
            }
            t.rem_euclid(n as i32) as u32
        }
    }
}

/// Sample one texel (nearest), returning the decoded (r, g, b, a) channels.
#[inline(always)]
fn sample_texel(
    m: PixMem,
    addr: u32,
    width: u32,
    height: u32,
    u: f32,
    v: f32,
    fmt: u8,
    au: u32,
    av: u32,
) -> Option<(u8, u8, u8, u8)> {
    if width == 0 || height == 0 {
        return None;
    }
    // Point sampling selects the texel containing the coordinate: texel i
    // covers u in [i/w, (i+1)/w), so the index is floor(u*w) remapped by
    // the address mode.
    let x = addr_index((u * width as f32).floor() as i32, width, au);
    let y = addr_index((v * height as f32).floor() as i32, height, av);
    let p = m.rd16(addr + (y * width + x) * 2).unwrap_or(0);
    Some(decode_texel(p, fmt))
}

/// Bilinear sample (D3DTFG_LINEAR), returning decoded (r, g, b, a) channels.
/// Texel centers sit at half-integer coordinates, so the footprint is
/// offset by 0.5; each tap is remapped by the address mode.
#[inline(always)]
fn sample_texel_linear(
    m: PixMem,
    addr: u32,
    width: u32,
    height: u32,
    u: f32,
    v: f32,
    fmt: u8,
    au: u32,
    av: u32,
) -> Option<(u8, u8, u8, u8)> {
    if width == 0 || height == 0 {
        return None;
    }
    let fx = u * width as f32 - 0.5;
    let fy = v * height as f32 - 0.5;
    let x0 = fx.floor() as i32;
    let y0 = fy.floor() as i32;
    let dx = fx - x0 as f32;
    let dy = fy - y0 as f32;
    // Each axis remaps once; the four taps share the two remapped indices
    // and the two row offsets.
    let (xa, xb) = (addr_index(x0, width, au), addr_index(x0 + 1, width, au));
    let (ra, rb) = (
        addr + addr_index(y0, height, av) * width * 2,
        addr + addr_index(y0 + 1, height, av) * width * 2,
    );
    let tap = |x: u32, row: u32| decode_texel(m.rd16(row + x * 2).unwrap_or(0), fmt);
    let (c00, c10, c01, c11) = (tap(xa, ra), tap(xb, ra), tap(xa, rb), tap(xb, rb));
    // Lerp each channel: top row c00->c10, bottom c01->c11, then across.
    let lerp = |a: u8, b: u8, c: u8, d: u8| {
        let top = a as f32 + (b as f32 - a as f32) * dx;
        let bot = c as f32 + (d as f32 - c as f32) * dx;
        (top + (bot - top) * dy) as u8
    };
    Some((
        lerp(c00.0, c10.0, c01.0, c11.0),
        lerp(c00.1, c10.1, c01.1, c11.1),
        lerp(c00.2, c10.2, c01.2, c11.2),
        lerp(c00.3, c10.3, c01.3, c11.3),
    ))
}

/// Interpolate a packed ARGB vertex color across three barycentric
/// weights, channel by channel. D3DSHADE_FLAT returns vertex a's color
/// for the whole primitive.
#[inline]
fn shade3(flat: bool, a: u32, b: u32, c: u32, w0: f32, w1: f32, w2: f32) -> u32 {
    if flat {
        return a;
    }
    let lerp = |shift: u32| {
        (w0 * ((a >> shift) & 0xff) as f32
            + w1 * ((b >> shift) & 0xff) as f32
            + w2 * ((c >> shift) & 0xff) as f32) as u32
    };
    (lerp(24).min(255) << 24)
        | (lerp(16).min(255) << 16)
        | (lerp(8).min(255) << 8)
        | lerp(0).min(255)
}

/// Same channel-wise lerp for a two-vertex segment.
#[inline]
fn shade2(flat: bool, a: u32, b: u32, w0: f32, w1: f32) -> u32 {
    if flat {
        return a;
    }
    let lerp =
        |shift: u32| (w0 * ((a >> shift) & 0xff) as f32 + w1 * ((b >> shift) & 0xff) as f32) as u32;
    (lerp(24).min(255) << 24)
        | (lerp(16).min(255) << 16)
        | (lerp(8).min(255) << 8)
        | lerp(0).min(255)
}

/// round(log2(rho)).max(0) for rho > 0 without a libm call. Writing
/// rho = 2^e * m with m in [1,2) gives round(log2 rho) = e + (m >=
/// sqrt(2)), a pure integer compare on the bit pattern. The only subtlety
/// is that `log2f` itself returns an f32, so values whose true log2 sits
/// within half an f32 ulp of a half-integer still round up — that window
/// is under ~64 mantissa ulp at any exponent, and mantissas within a
/// generous band of sqrt(2)'s defer to the real log2.
fn mip_level(rho: f32) -> usize {
    const SQRT2_MANT: u32 = 0x35_04f3;
    let r = rho.max(1e-9);
    let bits = r.to_bits();
    let mant = bits & 0x7f_ffff;
    if mant.abs_diff(SQRT2_MANT) <= 512 {
        return r.log2().round().max(0.0) as usize;
    }
    let e = (bits >> 23) as i32 - 127;
    (e + (mant >= SQRT2_MANT) as i32).max(0) as usize
}

/// Map a texel-space derivative magnitude to the (addr, w, h) of the mip
/// level it selects and the linear-filter flag: rho > 1 minifies (the
/// MINFILTER choice), anything smaller magnifies. Levels past the filled
/// chain clamp to the last uploaded mip.
fn mip_pick(t: &RastTargets, base: (u32, u32, u32), rho: f32) -> (u32, u32, u32, bool) {
    let (taddr, tw, th) = if rho > 0.0 && !t.tex_mips.is_empty() {
        let lvl = mip_level(rho);
        if lvl == 0 {
            base
        } else {
            t.tex_mips
                .get(lvl - 1)
                .copied()
                .or_else(|| t.tex_mips.last().copied())
                .unwrap_or(base)
        }
    } else {
        base
    };
    (
        taddr,
        tw,
        th,
        if rho > 1.0 {
            t.min_filter == 2
        } else {
            t.mag_filter == 2
        },
    )
}

/// aarch64 NEON span kernel for the dominant draw path (texture modulate
/// diffuse, opaque, RGB565 target, 16-bit z). It computes the same values
/// as the scalar pixel loop four lanes at a time — same operation order,
/// no fused mul-add — so outputs are bit-identical; texel fetches and
/// buffer writes stay scalar per lane since NEON has no gather and
/// `PixMem` is byte-addressed.
#[cfg(target_arch = "aarch64")]
pub(crate) mod neon {
    use super::*;
    use core::arch::aarch64::*;

    /// Exact `p / 255` for u8*u8 products (p <= 65025), verified
    /// exhaustively in tests.
    #[inline]
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn div255(p: uint16x4_t) -> uint16x4_t {
        let t = vadd_u16(p, vshr_n_u16(p, 8));
        vshr_n_u16(vadd_u16(t, vdup_n_u16(1)), 8)
    }

    /// Unpack a u32x4 of LUT texels (0xAABBGGRR) into (r, g, b, a) u16x4
    /// lanes.
    #[inline]
    #[target_feature(enable = "neon")]
    unsafe fn unpack_texels(dv: uint32x4_t) -> (uint16x4_t, uint16x4_t, uint16x4_t, uint16x4_t) {
        let ff = vdupq_n_u32(0xff);
        (
            vmovn_u32(vandq_u32(dv, ff)),
            vmovn_u32(vandq_u32(vshrq_n_u32(dv, 8), ff)),
            vmovn_u32(vandq_u32(vshrq_n_u32(dv, 16), ff)),
            vmovn_u32(vshrq_n_u32(dv, 24)),
        )
    }

    /// Remap four lanes' texel coordinates under one D3DTADDRESS_* mode,
    /// lane-identical to `addr_index`: an in-range index is the identity
    /// under every mode, so the vector fast path checks that and any
    /// other lane runs the scalar remap.
    #[inline]
    #[target_feature(enable = "neon")]
    unsafe fn remap_axis(t4: int32x4_t, n: u32, mode: u32) -> int32x4_t {
        let inr = vandq_u32(
            vcgeq_s32(t4, vdupq_n_s32(0)),
            vcltq_s32(t4, vdupq_n_s32(n as i32)),
        );
        if matches!(mode, 1..=3) && vminvq_u32(inr) == u32::MAX {
            return t4;
        }
        // Closed-form remaps for power-of-two sizes — the only sizes MM2
        // uploads — matching `addr_index_remapped` exactly and avoiding
        // the call (which spills every live NEON register).
        if n.is_power_of_two() {
            match mode {
                // WRAP: index mod n is the low bits.
                1 => return vandq_s32(t4, vdupq_n_s32(n as i32 - 1)),
                // CLAMP: pin to the edge texel.
                3 => {
                    return vmaxq_s32(vminq_s32(t4, vdupq_n_s32(n as i32 - 1)), vdupq_n_s32(0));
                }
                // MIRROR: period = t >> log2(n) (arithmetic shift is
                // floor-divide, matching the scalar); odd periods sample
                // the reflected index min(n - m, n - 1).
                2 => {
                    let p = vshlq_s32(t4, vdupq_n_s32(-(n.trailing_zeros() as i32)));
                    let m = vandq_s32(t4, vdupq_n_s32(n as i32 - 1));
                    let flip = vminq_s32(
                        vsubq_s32(vdupq_n_s32(n as i32), m),
                        vdupq_n_s32(n as i32 - 1),
                    );
                    let even = vceqq_s32(vandq_s32(p, vdupq_n_s32(1)), vdupq_n_s32(0));
                    return vbslq_s32(even, m, flip);
                }
                _ => {}
            }
        }
        let mut a = [0i32; 4];
        unsafe { vst1q_s32(a.as_mut_ptr(), t4) };
        let a = a.map(|t| addr_index(t, n, mode) as i32);
        unsafe { vld1q_s32(a.as_ptr()) }
    }

    /// `remap_axis` for the adjacent tap pair `lo`/`lo+1`: both are the
    /// identity when `lo` is in `[0, n-2]`, which is one mask compare
    /// for the pair instead of one per tap. Anything else remaps each
    /// tap through `remap_axis` (correct for every mode).
    #[inline]
    #[target_feature(enable = "neon")]
    unsafe fn remap_axis_pair(lo: int32x4_t, n: u32, mode: u32) -> (int32x4_t, int32x4_t) {
        let inr = vandq_u32(
            vcgeq_s32(lo, vdupq_n_s32(0)),
            vcltq_s32(lo, vdupq_n_s32(n as i32 - 1)),
        );
        if matches!(mode, 1..=3) && vminvq_u32(inr) == u32::MAX {
            return (lo, vaddq_s32(lo, vdupq_n_s32(1)));
        }
        (unsafe { remap_axis(lo, n, mode) }, unsafe {
            remap_axis(vaddq_s32(lo, vdupq_n_s32(1)), n, mode)
        })
    }

    /// RGB565 → RGBA conversion, 8 pixels per iteration. Lane-identical
    /// to the scalar `(r<<3|r>>2)` expansion — `vst4_u8` interleaves the
    /// four channel vectors straight into RGBA order.
    #[target_feature(enable = "neon")]
    pub(crate) unsafe fn conv_565(src: &[u8], dst: &mut [u8]) {
        let n = src.len() / 2;
        let (sp, dp) = (src.as_ptr() as *const u16, dst.as_mut_ptr());
        let m5 = vdupq_n_u16(0x1f);
        let a8 = vdup_n_u8(255);
        unsafe {
            let mut i = 0;
            while i + 8 <= n {
                let v = vld1q_u16(sp.add(i));
                let r = vshrq_n_u16(v, 11);
                let g = vandq_u16(vshrq_n_u16(v, 5), vdupq_n_u16(0x3f));
                let b = vandq_u16(v, m5);
                let px = uint8x8x4_t(
                    vmovn_u16(vorrq_u16(vshlq_n_u16(r, 3), vshrq_n_u16(r, 2))),
                    vmovn_u16(vorrq_u16(vshlq_n_u16(g, 2), vshrq_n_u16(g, 4))),
                    vmovn_u16(vorrq_u16(vshlq_n_u16(b, 3), vshrq_n_u16(b, 2))),
                    a8,
                );
                vst4_u8(dp.add(i * 4), px);
                i += 8;
            }
            for k in i..n {
                let v = *sp.add(k) as u32;
                let (r, g, b) = (v >> 11, (v >> 5) & 0x3f, v & 0x1f);
                let o = dp.add(k * 4);
                *o = (r << 3 | r >> 2) as u8;
                *o.add(1) = (g << 2 | g >> 4) as u8;
                *o.add(2) = (b << 3 | b >> 2) as u8;
                *o.add(3) = 255;
            }
        }
    }

    /// Per-command constants for `run`, built once per claimed class when
    /// the draw's state fits the fast path. Per-triangle values are read
    /// from the `&TriSetup` `run` takes instead of being copied in.
    pub(super) struct FastSpan<'m> {
        pub m: PixMem<'m>,
        pub t: &'m RastTargets,
        pub zbuf_addr: u32,
        pub zbuf_mask: u32,
        pub zshift: u32,
        pub zmax: f64,
        pub need_zcur: bool,
        pub base_level: (u32, u32, u32),
        /// True when every mip level `mip_pick` can select has its whole
        /// pixel extent inside the memory window — gathers then read raw
        /// instead of bounds-checking each texel.
        pub tex_ok: bool,
        pub flat: bool,
        pub textured: bool,
        /// SELECTARG1(TEXTURE) on both pipes: the texel is the color and
        /// its alpha is the source alpha — vertex colors never enter, so
        /// the diffuse interpolation and the *d/255 product are skipped.
        pub tex_only: bool,
    }

    impl FastSpan<'_> {
        /// Gather four nearest texels for one uniform (ta, tw, th) mip
        /// selection, lane-identical to `sample_texel`. The index math,
        /// address remap, and channel decode run in vectors; only the
        /// 16-bit texel loads stay scalar (NEON has no gather). Failing
        /// `pass` lanes fetch nothing and decode as 0, like the scalar
        /// loop's skipped lanes.
        #[target_feature(enable = "neon")]
        unsafe fn gather_point(
            &self,
            uu: float32x4_t,
            vv: float32x4_t,
            ta: u32,
            tw: u32,
            th: u32,
            pass: uint32x4_t,
        ) -> (uint16x4_t, uint16x4_t, uint16x4_t, uint16x4_t) {
            let t = self.t;
            let m = self.m;
            // Texel index = floor(u*tw): vcvtmq (round toward -inf) is
            // `.floor() as i32`, saturating like the scalar cast.
            let ix = vcvtmq_s32_f32(vmulq_f32(uu, vdupq_n_f32(tw as f32)));
            let iy = vcvtmq_s32_f32(vmulq_f32(vv, vdupq_n_f32(th as f32)));
            let rx = unsafe { remap_axis(ix, tw, t.addr_u) };
            let ry = unsafe { remap_axis(iy, th, t.addr_v) };
            let ofs = vshlq_n_u32(
                vaddq_u32(
                    vmulq_u32(vreinterpretq_u32_s32(ry), vdupq_n_u32(tw)),
                    vreinterpretq_u32_s32(rx),
                ),
                1,
            );
            let mut o = [0u32; 4];
            unsafe { vst1q_u32(o.as_mut_ptr(), ofs) };
            let lut = &*TEXEL_DECODE;
            let base = ((t.tex_fmt & 3) as usize) << 16;
            let mut dec = [0u32; 4];
            if self.tex_ok {
                // All selectable levels verified in-bounds at draw scope:
                // raw loads, and failing lanes decode garbage that `pass`
                // masks downstream (ANDed masks can never re-add a lane).
                let bp = m.b.as_ptr() as *const u8;
                for i in 0..4 {
                    // SAFETY: ta + o[i] < the verified level extent <= len.
                    let p = unsafe {
                        (bp.add(ta as usize + o[i] as usize) as *const u16).read_unaligned()
                    };
                    dec[i] = lut[base | p as usize];
                }
            } else {
                let mut pass_a = [0u32; 4];
                unsafe { vst1q_u32(pass_a.as_mut_ptr(), pass) };
                for i in 0..4 {
                    if pass_a[i] != 0 {
                        let p = m.rd16(ta.wrapping_add(o[i])).unwrap_or(0);
                        dec[i] = lut[base | p as usize];
                    }
                }
            }
            unsafe { unpack_texels(vld1q_u32(dec.as_ptr())) }
        }

        /// Gather four bilinear texels for one uniform selection,
        /// lane-identical to `sample_texel_linear`: two remapped indices
        /// per axis, four taps, then a channel-wise lerp in f32 with the
        /// same op order (mul then add — no fma) and the same
        /// truncate-and-saturate `as u8` via FCVTZU.
        #[target_feature(enable = "neon")]
        unsafe fn gather_linear(
            &self,
            uu: float32x4_t,
            vv: float32x4_t,
            ta: u32,
            tw: u32,
            th: u32,
            pass: uint32x4_t,
        ) -> (uint16x4_t, uint16x4_t, uint16x4_t, uint16x4_t) {
            let t = self.t;
            let m = self.m;
            let half = vdupq_n_f32(0.5);
            let fx = vsubq_f32(vmulq_f32(uu, vdupq_n_f32(tw as f32)), half);
            let fy = vsubq_f32(vmulq_f32(vv, vdupq_n_f32(th as f32)), half);
            let x0 = vcvtmq_s32_f32(fx);
            let y0 = vcvtmq_s32_f32(fy);
            let dx = vsubq_f32(fx, vcvtq_f32_s32(x0));
            let dy = vsubq_f32(fy, vcvtq_f32_s32(y0));
            let (xa, xb) = unsafe { remap_axis_pair(x0, tw, t.addr_u) };
            let (ya, yb) = unsafe { remap_axis_pair(y0, th, t.addr_v) };
            let twv = vdupq_n_u32(tw);
            let rowa = vmulq_u32(vreinterpretq_u32_s32(ya), twv);
            let rowb = vmulq_u32(vreinterpretq_u32_s32(yb), twv);
            let xa32 = vreinterpretq_u32_s32(xa);
            let xb32 = vreinterpretq_u32_s32(xb);
            // Tap offsets (y*w + x)*2 in c00/c10/c01/c11 order.
            let offs = [
                vshlq_n_u32(vaddq_u32(rowa, xa32), 1),
                vshlq_n_u32(vaddq_u32(rowa, xb32), 1),
                vshlq_n_u32(vaddq_u32(rowb, xa32), 1),
                vshlq_n_u32(vaddq_u32(rowb, xb32), 1),
            ];
            let mut oa = [[0u32; 4]; 4];
            for (o, v) in oa.iter_mut().zip(offs) {
                unsafe { vst1q_u32(o.as_mut_ptr(), v) };
            }
            let lut = &*TEXEL_DECODE;
            let base = ((t.tex_fmt & 3) as usize) << 16;
            let mut taps = [[0u32; 4]; 4];
            if self.tex_ok {
                // SAFETY: as in gather_point — every tap offset lands
                // inside a verified in-bounds level extent.
                let bp = m.b.as_ptr() as *const u8;
                for i in 0..4 {
                    for (t_, o) in taps.iter_mut().zip(oa.iter()) {
                        let p = unsafe {
                            (bp.add(ta as usize + o[i] as usize) as *const u16).read_unaligned()
                        };
                        t_[i] = lut[base | p as usize];
                    }
                }
            } else {
                let mut pass_a = [0u32; 4];
                unsafe { vst1q_u32(pass_a.as_mut_ptr(), pass) };
                for i in 0..4 {
                    if pass_a[i] != 0 {
                        for (t_, o) in taps.iter_mut().zip(oa.iter()) {
                            let p = m.rd16(ta.wrapping_add(o[i])).unwrap_or(0);
                            t_[i] = lut[base | p as usize];
                        }
                    }
                }
            }
            let ff = vdupq_n_u32(0xff);
            // Channel shift as a runtime vector so the closure stays
            // generic over r/g/b/a.
            let ch = |sh: i32| {
                // vshl with a negative amount shifts right.
                let shv = vdupq_n_s32(-sh);
                let e = |v: uint32x4_t| vcvtq_f32_u32(vandq_u32(vshlq_u32(v, shv), ff));
                let (a, b, c, d) = (
                    e(unsafe { vld1q_u32(taps[0].as_ptr()) }),
                    e(unsafe { vld1q_u32(taps[1].as_ptr()) }),
                    e(unsafe { vld1q_u32(taps[2].as_ptr()) }),
                    e(unsafe { vld1q_u32(taps[3].as_ptr()) }),
                );
                let top = vaddq_f32(a, vmulq_f32(vsubq_f32(b, a), dx));
                let bot = vaddq_f32(c, vmulq_f32(vsubq_f32(d, c), dx));
                let r = vaddq_f32(top, vmulq_f32(vsubq_f32(bot, top), dy));
                // `as u8`: FCVTZU truncates and saturates; min folds to
                // the u8 bound before the narrowing move.
                vmovn_u32(vminq_u32(vcvtq_u32_f32(r), vdupq_n_u32(255)))
            };
            (ch(0), ch(8), ch(16), ch(24))
        }

        /// Rasterize every covered scanline in `[first, max_y)` stepping
        /// `row_step` rows at a time, four lanes per chunk — the last
        /// chunk masks its excess lanes. The bound solve and row bases
        /// come from `super::row_setup`, exactly as the scalar loop
        /// computes them; folding the row loop in here keeps the splats
        /// and draw constants in registers across rows.
        #[target_feature(enable = "neon")]
        pub(super) unsafe fn run_rows(
            &self,
            tri: &super::TriSetup,
            first: i32,
            max_y: i32,
            row_step: usize,
            stride: u32,
            zstride: u32,
            written: &mut u32,
            last: &mut u32,
        ) {
            let t = self.t;
            let m = self.m;
            // SAFETY (all vld1/vst1 in this fn): unaligned-tolerant NEON
            // accesses into live stack arrays.
            let iota: float32x4_t = unsafe { vld1q_f32([0.0, 1.0, 2.0, 3.0].as_ptr()) };
            let iota_i: int32x4_t = unsafe { vld1q_s32([0, 1, 2, 3].as_ptr()) };
            let one4 = vdupq_n_f32(1.0);
            let zero4 = vdupq_n_f32(0.0);
            let inv_area_v = vdupq_n_f32(tri.inv_area);
            let dw0dx_v = vdupq_n_f32(tri.dw0dx);
            let dw1dx_v = vdupq_n_f32(tri.dw1dx);
            let area_v = vdupq_n_f32(tri.area);
            let gwsum = vdupq_n_f32(tri.g_wsum);
            let guw = vdupq_n_f32(tri.g_uw);
            let gvw = vdupq_n_f32(tri.g_vw);
            let gu = vdupq_n_f32(tri.g_u);
            let gv = vdupq_n_f32(tri.g_v);
            let gdr = vdupq_n_f32(tri.g_diff.0);
            let gdg = vdupq_n_f32(tri.g_diff.1);
            let gdb = vdupq_n_f32(tri.g_diff.2);
            let gda = vdupq_n_f32(tri.g_diff.3);
            let az = vdupq_n_f32(tri.a.z);
            let bz = vdupq_n_f32(tri.b.z);
            let cz = vdupq_n_f32(tri.c.z);
            let zmax = vdupq_n_f64(self.zmax);
            let zsh = vdupq_n_s64(self.zshift as i64);
            let zmask32 = vdupq_n_u32(self.zbuf_mask);
            let zw = vdupq_n_u32(t.zbuf_width);
            let zwrite_on = t.zwrite != 0;
            // Whole-window memory bound: the widest chunk access is an
            // 8-byte vector at px*2, so `row + px_hi*2 + 8` covers every
            // lane the loop can reach. Rows passing it collapse the
            // per-chunk rd16x4/wr16x4 bounds checks into raw ld1/st1.
            let lim = self.m.b.len() as u64;
            let bp = self.m.b.as_ptr() as *const u8;
            for py in (first..max_y).step_by(row_step) {
                let Some(r) = super::row_setup(tri, py, t) else {
                    continue;
                };
                let (px_lo, px_hi) = (r.px_lo, r.px_hi);
                let (w0b, w1b) = (r.w0, r.w1);
                let (wsum_b, unum_b, vnum_b, uaff_b, vaff_b) =
                    (r.wsum_b, r.unum_b, r.vnum_b, r.uaff_b, r.vaff_b);
                let diff_b = r.diff_b;
                let fog_f = r.fog_f;
                let zrow = self.zbuf_addr.wrapping_add(py as u32 * zstride);
                let rtrow = t.rt_addr.wrapping_add(py as u32 * stride);
                // Row-level z eligibility: buffer bound, row inside it,
                // and the func/write combination live — the same terms
                // the scalar loop folds into `z_in`.
                let zrow_ok = self.zbuf_addr != 0
                    && (py as u32) < t.zbuf_height
                    && (zwrite_on || t.zfunc < 8);
                let zraw = zrow_ok && zrow as u64 + px_hi as u64 * 2 + 8 <= lim;
                let rtraw = rtrow as u64 + px_hi as u64 * 2 + 8 <= lim;

                let mut px = px_lo;
                // The last partial chunk runs with the excess lanes
                // masked — cheaper than paying the full scalar pixel
                // path for 1-3 tail pixels.
                while px <= px_hi {
                    // Interior chunks (all four lanes inside the span) skip
                    // the lane-mask vector setup; edge chunks compute it.
                    let interior = px + 3 <= px_hi;
                    let lane_ok = if interior {
                        vdupq_n_u32(u32::MAX)
                    } else {
                        vcleq_s32(vaddq_s32(vdupq_n_s32(px), iota_i), vdupq_n_s32(px_hi))
                    };
                    let dxf = vaddq_f32(vdupq_n_f32((px - px_lo) as f32), iota);
                    // Depth field for all lanes, then a per-lane eligibility
                    // and pass mask matching `z_in`/`z_passes`. With no live
                    // z the whole block collapses to an all-pass mask. An
                    // interior chunk fully inside the z-buffer row has every
                    // lane eligible — no mask math at all.
                    let all_zin = zrow_ok && interior && (px as u32 + 3) < t.zbuf_width;
                    let zin = if zrow_ok {
                        if all_zin {
                            lane_ok
                        } else {
                            let pxv = vaddq_s32(vdupq_n_s32(px), iota_i);
                            vandq_u32(vcltq_u32(vreinterpretq_u32_s32(pxv), zw), lane_ok)
                        }
                    } else {
                        vdupq_n_u32(0)
                    };
                    let mut zf = vdupq_n_u32(0);
                    let mut zcur_v = vdupq_n_u32(0);
                    let mut zin_a = [0u32; 4];
                    let mut pass = lane_ok;
                    if zrow_ok {
                        // The barycentric weights only feed `znum` — keep
                        // them inside the z-live block so a z-less draw
                        // skips them entirely.
                        let w0v = vaddq_f32(vdupq_n_f32(w0b), vmulq_f32(dxf, dw0dx_v));
                        let w1v = vaddq_f32(vdupq_n_f32(w1b), vmulq_f32(dxf, dw1dx_v));
                        let w2v = vsubq_f32(vsubq_f32(area_v, w0v), w1v);
                        let alpha = vmulq_f32(w0v, inv_area_v);
                        let beta = vmulq_f32(w1v, inv_area_v);
                        let gamma = vmulq_f32(w2v, inv_area_v);
                        let znum = vaddq_f32(
                            vaddq_f32(vmulq_f32(alpha, az), vmulq_f32(beta, bz)),
                            vmulq_f32(gamma, cz),
                        );
                        let zc = vminnmq_f32(vmaxnmq_f32(znum, zero4), one4);
                        let zlo = vcvtq_u64_f64(vmulq_f64(vcvt_f64_f32(vget_low_f32(zc)), zmax));
                        let zhi = vcvtq_u64_f64(vmulq_f64(vcvt_high_f64_f32(zc), zmax));
                        zf = vcombine_u32(
                            vmovn_u64(vshlq_u64(zlo, zsh)),
                            vmovn_u64(vshlq_u64(zhi, zsh)),
                        );

                        if self.need_zcur {
                            // The four lanes are consecutive u16s: one 8-byte
                            // load replaces four bounds-checked reads. Lanes
                            // with `zin == 0` read dead bytes that `pass`
                            // masks out below (they never compare or write).
                            if zraw {
                                // SAFETY: `zraw` proved px_hi*2+8 inside memory.
                                zcur_v = unsafe {
                                    vmovl_u16(vld1_u16(
                                        bp.add(zrow as usize + px as usize * 2) as *const u16
                                    ))
                                };
                            } else if let Some(w) = m.rd16x4(zrow + px as u32 * 2) {
                                zcur_v = unsafe { vmovl_u16(vld1_u16(w.as_ptr())) };
                            } else {
                                unsafe { vst1q_u32(zin_a.as_mut_ptr(), zin) };
                                let mut zcur = [0u32; 4];
                                for (i, zc) in zcur.iter_mut().enumerate() {
                                    if zin_a[i] != 0 {
                                        *zc = depth_read(m, zrow + (px + i as i32) as u32 * 2, 2);
                                    }
                                }
                                zcur_v = unsafe { vld1q_u32(zcur.as_ptr()) };
                            }
                        }
                        let zcurm = vandq_u32(zcur_v, zmask32);
                        let zpass = match t.zfunc {
                            1 => vdupq_n_u32(0),
                            2 => vcltq_u32(zf, zcurm),
                            3 => vceqq_u32(zf, zcurm),
                            4 => vcleq_u32(zf, zcurm),
                            5 => vcgtq_u32(zf, zcurm),
                            6 => vmvnq_u32(vceqq_u32(zf, zcurm)),
                            7 => vcgeq_u32(zf, zcurm),
                            _ => vdupq_n_u32(u32::MAX),
                        };
                        // Proceed where !z_in or the test passed; a fully
                        // eligible interior chunk reduces the mask to zpass.
                        pass = if all_zin {
                            zpass
                        } else {
                            vandq_u32(vorrq_u32(vmvnq_u32(zin), zpass), lane_ok)
                        };
                    }

                    // Whole-chunk exit: every lane failed the depth test (or
                    // fell off the span) — alpha-test below can only remove
                    // lanes, so nothing after this can write. Overdrawn
                    // frames spend most chunks here.
                    if vmaxvq_u32(pass) == 0 {
                        px += 4;
                        continue;
                    }

                    // `wsum` feeds the `1/wsum` divide (only when vertex w
                    // isn't uniform) and the per-pixel fog gate; `uaff`/`vaff`
                    // are the non-perspective texcoords, selected only where
                    // `persp_m` has a clear lane — impossible for a const_w
                    // tri. Skip all four when they're provably dead.
                    let need_w = tri.const_w == 0.0 || (t.fog_linear && fog_f.is_none());
                    let wsum = if need_w {
                        vaddq_f32(vdupq_n_f32(wsum_b), vmulq_f32(dxf, gwsum))
                    } else {
                        zero4
                    };
                    // const_w means wsum == w != 0 on every lane, so the
                    // w!=0 mask is constant all-ones (the fog mix still
                    // consumes it in the fog_f=Some arm).
                    let wnz = if need_w {
                        vmvnq_u32(vceqq_f32(wsum, zero4))
                    } else {
                        vdupq_n_u32(u32::MAX)
                    };
                    let unum = vaddq_f32(vdupq_n_f32(unum_b), vmulq_f32(dxf, guw));
                    let vnum = vaddq_f32(vdupq_n_f32(vnum_b), vmulq_f32(dxf, gvw));
                    let uaff = if tri.const_w == 0.0 {
                        vaddq_f32(vdupq_n_f32(uaff_b), vmulq_f32(dxf, gu))
                    } else {
                        zero4
                    };
                    let vaff = if tri.const_w == 0.0 {
                        vaddq_f32(vdupq_n_f32(vaff_b), vmulq_f32(dxf, gv))
                    } else {
                        zero4
                    };
                    // The diffuse interpolation is only consumed by the
                    // MODULATE product; SELECTARG1(TEXTURE) passthrough
                    // never touches it.
                    let diff = if self.tex_only {
                        None
                    } else {
                        Some((
                            vaddq_f32(vdupq_n_f32(diff_b.0), vmulq_f32(dxf, gdr)),
                            vaddq_f32(vdupq_n_f32(diff_b.1), vmulq_f32(dxf, gdg)),
                            vaddq_f32(vdupq_n_f32(diff_b.2), vmulq_f32(dxf, gdb)),
                            vaddq_f32(vdupq_n_f32(diff_b.3), vmulq_f32(dxf, gda)),
                        ))
                    };

                    // Perspective or affine texture coordinates per lane.
                    // `pass` is spilled to `pass_a` only where a caller
                    // actually needs the lanes (out-of-bounds gathers, the
                    // mixed mip-selection fallback) — not on every chunk.
                    let (tr, tg, tb, tal) = if !self.textured {
                        // Failed lanes keep 0 like the scalar path's
                        // untouched arrays; passing lanes sample white.
                        let pm = vmovn_u32(pass);
                        let w = vand_u16(vdup_n_u16(0xff), pm);
                        (w, w, w, w)
                    } else {
                        let (iw, persp_m) = if tri.const_w != 0.0 {
                            (vdupq_n_f32(tri.const_w), vdupq_n_u32(u32::MAX))
                        } else {
                            (vdivq_f32(one4, wsum), wnz)
                        };
                        let uu = vbslq_f32(persp_m, vmulq_f32(unum, iw), uaff);
                        let vv = vbslq_f32(persp_m, vmulq_f32(vnum, iw), vaff);
                        // The mip/filter pick is per-pixel only when vertex w
                        // varies; `tri_tex` already holds the uniform pick.
                        // A per-lane pick that still lands on one level for
                        // all four lanes takes the vector gather too.
                        let sel: [(u32, u32, u32, bool); 4] = match tri.tri_tex {
                            Some(s) => [s; 4],
                            None => {
                                let rho = match tri.uv_grad {
                                    Some((
                                        (_, _),
                                        (_, _),
                                        (duw0, duw1),
                                        (dvw0, dvw1),
                                        (dw0, dw1),
                                    )) => {
                                        let twv = vdupq_n_f32(t.tex_width as f32);
                                        let thv = vdupq_n_f32(t.tex_height as f32);
                                        let t1 =
                                        |duw: f32, dw: f32, wn: float32x4_t, sc: float32x4_t| {
                                            // |duw - wn*dw| * iw * texdim
                                            vabsq_f32(vmulq_f32(
                                                vmulq_f32(
                                                    vsubq_f32(
                                                        vdupq_n_f32(duw),
                                                        vmulq_f32(wn, vdupq_n_f32(dw)),
                                                    ),
                                                    iw,
                                                ),
                                                sc,
                                            ))
                                        };
                                        let rp = vmaxnmq_f32(
                                            vmaxnmq_f32(
                                                vmaxnmq_f32(
                                                    t1(duw0, dw0, uu, twv),
                                                    t1(dvw0, dw0, vv, thv),
                                                ),
                                                t1(duw1, dw1, uu, twv),
                                            ),
                                            t1(dvw1, dw1, vv, thv),
                                        );
                                        vbslq_f32(persp_m, rp, vdupq_n_f32(tri.rho_aff))
                                    }
                                    None => zero4,
                                };
                                let mut ra = [0f32; 4];
                                unsafe { vst1q_f32(ra.as_mut_ptr(), rho) };
                                ra.map(|r| mip_pick(t, self.base_level, r))
                            }
                        };
                        if sel[0] == sel[1] && sel[1] == sel[2] && sel[2] == sel[3] {
                            let (ta, tw, th, lin) = sel[0];
                            if tw == 0 || th == 0 {
                                // `sample_texel*` returns None for a
                                // zero-sized level -> magenta on pass lanes.
                                let pm = vmovn_u32(pass);
                                (
                                    vand_u16(vdup_n_u16(0xff), pm),
                                    vdup_n_u16(0),
                                    vdup_n_u16(0),
                                    vand_u16(vdup_n_u16(0xff), pm),
                                )
                            } else if lin {
                                unsafe { self.gather_linear(uu, vv, ta, tw, th, pass) }
                            } else {
                                unsafe { self.gather_point(uu, vv, ta, tw, th, pass) }
                            }
                        } else {
                            // The four lanes picked different mip levels or
                            // filters — rare; keep the scalar per-lane path.
                            let mut pass_a = [0u32; 4];
                            unsafe { vst1q_u32(pass_a.as_mut_ptr(), pass) };
                            let mut ua = [0f32; 4];
                            let mut va = [0f32; 4];
                            unsafe { vst1q_f32(ua.as_mut_ptr(), uu) };
                            unsafe { vst1q_f32(va.as_mut_ptr(), vv) };
                            let mut tr = [0u16; 4];
                            let mut tg = [0u16; 4];
                            let mut tb = [0u16; 4];
                            let mut tal = [0u16; 4];
                            for i in 0..4 {
                                if pass_a[i] == 0 {
                                    continue;
                                }
                                let (ta, tw, th, lin) = sel[i];
                                let (r, g, b, al) = if lin {
                                    sample_texel_linear(
                                        m, ta, tw, th, ua[i], va[i], t.tex_fmt, t.addr_u, t.addr_v,
                                    )
                                } else {
                                    sample_texel(
                                        m, ta, tw, th, ua[i], va[i], t.tex_fmt, t.addr_u, t.addr_v,
                                    )
                                }
                                .unwrap_or((0xff, 0, 0, 0xff));
                                tr[i] = r as u16;
                                tg[i] = g as u16;
                                tb[i] = b as u16;
                                tal[i] = al as u16;
                            }
                            (
                                unsafe { vld1_u16(tr.as_ptr()) },
                                unsafe { vld1_u16(tg.as_ptr()) },
                                unsafe { vld1_u16(tb.as_ptr()) },
                                unsafe { vld1_u16(tal.as_ptr()) },
                            )
                        }
                    };

                    let (mut ro, mut go, mut bo, sa) = if let Some((dfr, dfg, dfb, dfa)) = diff {
                        // Interpolated diffuse channels clamped to u8, matching
                        // `(x as u32).min(255)`.
                        let c255 = |v: float32x4_t| {
                            vmovn_u32(vminq_u32(vcvtq_u32_f32(v), vdupq_n_u32(255)))
                        };
                        let (dr, dg, db, da) = if self.flat {
                            (
                                vdup_n_u16(((tri.a.diffuse >> 16) & 0xff) as u16),
                                vdup_n_u16(((tri.a.diffuse >> 8) & 0xff) as u16),
                                vdup_n_u16((tri.a.diffuse & 0xff) as u16),
                                vdup_n_u16((tri.a.diffuse >> 24) as u16),
                            )
                        } else {
                            (c255(dfr), c255(dfg), c255(dfb), c255(dfa))
                        };
                        (
                            unsafe { div255(vmul_u16(tr, dr)) },
                            unsafe { div255(vmul_u16(tg, dg)) },
                            unsafe { div255(vmul_u16(tb, db)) },
                            unsafe { div255(vmul_u16(tal, da)) },
                        )
                    } else {
                        (tr, tg, tb, tal)
                    };

                    // Linear fog: rgb -> rgb*f + fc*(1-f), same op order as
                    // the scalar; lanes with w_sum == 0 keep the unfogged
                    // color and a NaN factor yields 0 like `NaN as u8`.
                    if t.fog_linear {
                        let fv = match fog_f {
                            Some(f) => vdupq_n_f32(f),
                            None => {
                                let fraw = vdivq_f32(
                                    vsubq_f32(vdupq_n_f32(t.fog_end), vdivq_f32(one4, wsum)),
                                    vdupq_n_f32(t.fog_end - t.fog_start),
                                );
                                let fcl = vminnmq_f32(vmaxnmq_f32(fraw, zero4), one4);
                                vbslq_f32(vceqq_f32(fraw, fraw), fcl, fraw)
                            }
                        };
                        let invf = vsubq_f32(one4, fv);
                        let wnz16 = vmovn_u32(wnz);
                        let mix = |c: uint16x4_t, fc: u8| {
                            vmovn_u32(vcvtq_u32_f32(vaddq_f32(
                                vmulq_f32(vcvtq_f32_u32(vmovl_u16(c)), fv),
                                vmulq_f32(vdupq_n_f32(fc as f32), invf),
                            )))
                        };
                        ro = vbsl_u16(wnz16, mix(ro, t.fog_rgb.0), ro);
                        go = vbsl_u16(wnz16, mix(go, t.fog_rgb.1), go);
                        bo = vbsl_u16(wnz16, mix(bo, t.fog_rgb.2), bo);
                    }

                    // Alpha test gates both writes, as in the scalar.
                    if t.alpha_test != 0 {
                        let sa32 = vmovl_u16(sa);
                        let aref = vdupq_n_u32(t.alpha_ref);
                        let am = match t.alpha_func {
                            1 => vdupq_n_u32(0),
                            2 => vcltq_u32(sa32, aref),
                            3 => vceqq_u32(sa32, aref),
                            4 => vcleq_u32(sa32, aref),
                            5 => vcgtq_u32(sa32, aref),
                            6 => vmvnq_u32(vceqq_u32(sa32, aref)),
                            7 => vcgeq_u32(sa32, aref),
                            _ => vdupq_n_u32(u32::MAX),
                        };
                        pass = vandq_u32(pass, am);
                    }

                    let mut col = vorr_u16(
                        vorr_u16(
                            vshl_n_u16(vshr_n_u16(ro, 3), 11),
                            vshl_n_u16(vshr_n_u16(go, 2), 5),
                        ),
                        vshr_n_u16(bo, 3),
                    );

                    // Ordered Bayer dither: the per-lane threshold is the
                    // row's 4-entry pattern rotated by px&3 — precomputed
                    // for all 16 (row, rotation) pairs so a chunk needs
                    // one indexed load.
                    if t.dither {
                        const BAYER: [[u16; 4]; 4] =
                            [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
                        const DITHER_ROT: [u16; 64] = {
                            let mut t = [0u16; 64];
                            let mut r = 0;
                            while r < 4 {
                                let mut k = 0;
                                while k < 4 {
                                    let mut l = 0;
                                    while l < 4 {
                                        t[(r * 4 + k) * 4 + l] = BAYER[r][(k + l) & 3];
                                        l += 1;
                                    }
                                    k += 1;
                                }
                                r += 1;
                            }
                            t
                        };
                        let t4 = unsafe {
                            vld1_u16(
                                DITHER_ROT[((py as usize & 3) * 4 + (px as usize & 3)) * 4..]
                                    .as_ptr(),
                            )
                        };
                        let r5 = vmin_u16(
                            vshr_n_u16(vadd_u16(ro, vshr_n_u16(t4, 1)), 3),
                            vdup_n_u16(31),
                        );
                        let g6 = vmin_u16(
                            vshr_n_u16(vadd_u16(go, vshr_n_u16(t4, 2)), 2),
                            vdup_n_u16(63),
                        );
                        let b5 = vmin_u16(
                            vshr_n_u16(vadd_u16(bo, vshr_n_u16(t4, 1)), 3),
                            vdup_n_u16(31),
                        );
                        col = vorr_u16(vorr_u16(vshl_n_u16(r5, 11), vshl_n_u16(g6, 5)), b5);
                    }

                    // SRCALPHA/INVSRCALPHA and ONE/ONE — the pairs MM2
                    // programs. The dst read is a scalar gather like zcur;
                    // failing lanes' zeroed dst blends to garbage that
                    // `pass` discards. ONE/ONE is the same s*fa + d*fb
                    // shape with both factors 1.
                    if t.alpha_blend != 0 {
                        // Four consecutive u16s, same as the zcur gather:
                        // failed lanes read dead bytes that `pass` discards.
                        let dch = if rtraw {
                            // SAFETY: `rtraw` proved px_hi*2+8 inside memory.
                            unsafe {
                                vld1_u16(bp.add(rtrow as usize + px as usize * 2) as *const u16)
                            }
                        } else {
                            match m.rd16x4(rtrow + px as u32 * 2) {
                                Some(w) => unsafe { vld1_u16(w.as_ptr()) },
                                None => {
                                    let mut da = [0u16; 4];
                                    let mut pass_a = [0u32; 4];
                                    unsafe { vst1q_u32(pass_a.as_mut_ptr(), pass) };
                                    for (i, d) in da.iter_mut().enumerate() {
                                        if pass_a[i] != 0 {
                                            *d = depth_read(
                                                m,
                                                rtrow + (px + i as i32) as u32 * 2,
                                                2,
                                            )
                                                as u16;
                                        }
                                    }
                                    unsafe { vld1_u16(da.as_ptr()) }
                                }
                            }
                        };
                        // Channel math stays in u16 lanes — sa+inv == 255
                        // and 63*255*2 + 128 < 2^16 — so the lerp needs no
                        // clamp and matches `blend_565` bit-for-bit.
                        let b31 = vdup_n_u16(0x1f);
                        let b63 = vdup_n_u16(0x3f);
                        if t.src_blend == 5 {
                            // SRCALPHA/INVSRCALPHA: integer lerp
                            // (s*sa + d*(255-sa) + 128) >> 8 per channel.
                            let inv = vsub_u16(vdup_n_u16(255), sa);
                            let half = vdup_n_u16(128);
                            let lerp = |s: uint16x4_t, d: uint16x4_t| {
                                vshr_n_u16(
                                    vadd_u16(vadd_u16(vmul_u16(s, sa), vmul_u16(d, inv)), half),
                                    8,
                                )
                            };
                            let r = lerp(vshr_n_u16(col, 11), vshr_n_u16(dch, 11));
                            let g = lerp(
                                vand_u16(vshr_n_u16(col, 5), b63),
                                vand_u16(vshr_n_u16(dch, 5), b63),
                            );
                            let b = lerp(vand_u16(col, b31), vand_u16(dch, b31));
                            col = vorr_u16(vorr_u16(vshl_n_u16(r, 11), vshl_n_u16(g, 5)), b);
                        } else {
                            // ONE/ONE: saturating add per channel.
                            let r =
                                vmin_u16(vadd_u16(vshr_n_u16(col, 11), vshr_n_u16(dch, 11)), b31);
                            let g = vmin_u16(
                                vadd_u16(
                                    vand_u16(vshr_n_u16(col, 5), b63),
                                    vand_u16(vshr_n_u16(dch, 5), b63),
                                ),
                                b63,
                            );
                            let b = vmin_u16(vadd_u16(vand_u16(col, b31), vand_u16(dch, b31)), b31);
                            col = vorr_u16(vorr_u16(vshl_n_u16(r, 11), vshl_n_u16(g, 5)), b);
                        }
                    }

                    // (zcur & !mask) | zfield for the write; scalar per lane.
                    let zfin = vorrq_u32(vandq_u32(zcur_v, vmvnq_u32(zmask32)), zf);
                    let mut nw = 0u32;
                    let mut lc = *last;
                    // Interior chunks are all-pass: one 8-byte store per
                    // buffer replaces four bounds-checked writes. Windows
                    // that fall off the buffer end take the per-lane loop,
                    // which drops each out-of-range lane like `wr`. The lane
                    // arrays materialize only inside those rare tails.
                    let full = vminvq_u32(pass) == u32::MAX;
                    if zwrite_on {
                        if full && vminvq_u32(zin) == u32::MAX {
                            if zraw {
                                // SAFETY: `zraw` proved px_hi*2+8 inside memory.
                                unsafe {
                                    vst1_u16(
                                        bp.add(zrow as usize + px as usize * 2) as *mut u16,
                                        vmovn_u32(zfin),
                                    )
                                };
                            } else {
                                let mut za = [0u16; 4];
                                unsafe { vst1_u16(za.as_mut_ptr(), vmovn_u32(zfin)) };
                                if !m.wr16x4(zrow + px as u32 * 2, za) {
                                    let mut zf_a = [0u32; 4];
                                    unsafe { vst1q_u32(zf_a.as_mut_ptr(), zfin) };
                                    for (i, &zf) in zf_a.iter().enumerate() {
                                        depth_write(m, zrow + (px + i as i32) as u32 * 2, 2, zf);
                                    }
                                }
                            }
                        } else {
                            let mut zf_a = [0u32; 4];
                            let mut pass_a = [0u32; 4];
                            unsafe { vst1q_u32(zf_a.as_mut_ptr(), zfin) };
                            unsafe { vst1q_u32(zin_a.as_mut_ptr(), zin) };
                            unsafe { vst1q_u32(pass_a.as_mut_ptr(), pass) };
                            for i in 0..4 {
                                if pass_a[i] != 0 && zin_a[i] != 0 {
                                    depth_write(m, zrow + (px + i as i32) as u32 * 2, 2, zf_a[i]);
                                }
                            }
                        }
                    }
                    let wide = full
                        && if rtraw {
                            // SAFETY: `rtraw` proved px_hi*2+8 inside memory.
                            unsafe {
                                vst1_u16(bp.add(rtrow as usize + px as usize * 2) as *mut u16, col)
                            };
                            true
                        } else {
                            let mut col_a = [0u16; 4];
                            unsafe { vst1_u16(col_a.as_mut_ptr(), col) };
                            m.wr16x4(rtrow + px as u32 * 2, col_a)
                        };
                    if wide {
                        nw = 4;
                        lc = vget_lane_u16(col, 3) as u32;
                    } else {
                        let mut col_a = [0u16; 4];
                        let mut pass_a = [0u32; 4];
                        unsafe { vst1_u16(col_a.as_mut_ptr(), col) };
                        unsafe { vst1q_u32(pass_a.as_mut_ptr(), pass) };
                        for i in 0..4 {
                            if pass_a[i] == 0 {
                                continue;
                            }
                            depth_write(m, rtrow + (px + i as i32) as u32 * 2, 2, col_a[i] as u32);
                            nw += 1;
                            lc = col_a[i] as u32;
                        }
                    }
                    *written += nw;
                    *last = lc;
                    px += 4;
                }
            }
        }
    }
}

static WARNED_TSS_OPS: LazyLock<Mutex<HashSet<u32>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
static WARNED_TSS_ARGS: LazyLock<Mutex<HashSet<u32>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Resolve a D3DTA_* texture-stage argument to an (r, g, b, a) quadruple.
/// The low four bits select the source (DIFFUSE/CURRENT/TEXTURE/TFACTOR);
/// ALPHAREPLICATE broadcasts alpha into the color channels and COMPLEMENT
/// inverts the result. SPECULAR and TEMP are not modelled: they resolve to
/// the texture argument and are reported once.
#[inline]
fn tss_resolve(
    arg: u32,
    texel: (u8, u8, u8, u8),
    diffuse: u32,
    specular: u32,
    tfactor: u32,
) -> (u8, u8, u8, u8) {
    // Selectors outside the modelled set were already reported when the
    // draw decoded its stage-0 args; they resolve to TEXTURE here.
    let mut c = match arg & 0xf {
        // D3DTA_CURRENT on stage 0 is the interpolated vertex color.
        0 | 1 => (
            ((diffuse >> 16) & 0xff) as u8,
            ((diffuse >> 8) & 0xff) as u8,
            (diffuse & 0xff) as u8,
            ((diffuse >> 24) & 0xff) as u8,
        ),
        3 => (
            ((tfactor >> 16) & 0xff) as u8,
            ((tfactor >> 8) & 0xff) as u8,
            (tfactor & 0xff) as u8,
            ((tfactor >> 24) & 0xff) as u8,
        ),
        4 => (
            ((specular >> 16) & 0xff) as u8,
            ((specular >> 8) & 0xff) as u8,
            (specular & 0xff) as u8,
            ((specular >> 24) & 0xff) as u8,
        ),
        _ => texel,
    };
    if arg & 0x20 != 0 {
        c = (c.3, c.3, c.3, c.3);
    }
    if arg & 0x10 != 0 {
        c = (255 - c.0, 255 - c.1, 255 - c.2, 255 - c.3);
    }
    c
}

fn tss_warn_op(op: u32) {
    let mut warned = WARNED_TSS_OPS.lock().unwrap_or_else(|e| e.into_inner());
    if warned.insert(op) {
        log::warn!("unhandled D3DTSS op {op} - treated as MODULATE");
    }
}

/// Apply a D3DTOP_* color operator to resolved arguments, returning
/// (r, g, b). `tex_a`/`diff_a` feed the BLEND*ALPHA variants. Operators
/// outside the implemented set are reported once and treated as MODULATE.
fn tss_color_op(
    op: u32,
    a1: (u8, u8, u8, u8),
    a2: (u8, u8, u8, u8),
    tex_a: u8,
    diff_a: u8,
) -> (u8, u8, u8) {
    let mul = |x: u8, y: u8, scale: u32| ((x as u32 * y as u32 * scale) / 255).min(255) as u8;
    // Applies the op's per-channel function to the rgb lanes; a macro so
    // each arm's closure stays statically dispatched in the pixel loop.
    macro_rules! ch {
        ($f:expr) => {{
            let f = $f;
            (f(a1.0, a2.0), f(a1.1, a2.1), f(a1.2, a2.2))
        }};
    }
    match op {
        // DISABLE leaves the second argument (current/diffuse) as the color.
        1 | 3 => (a2.0, a2.1, a2.2),
        2 => (a1.0, a1.1, a1.2),
        4 => ch!(|x, y| mul(x, y, 1)),
        5 => ch!(|x, y| mul(x, y, 2)),
        6 => ch!(|x, y| mul(x, y, 4)),
        7 => ch!(|x, y| (x as u16 + y as u16).min(255) as u8),
        8 => ch!(|x, y| (x as i32 + y as i32 - 128).clamp(0, 255) as u8),
        9 => ch!(|x, y| ((x as i32 + y as i32 - 128) * 2).clamp(0, 255) as u8),
        10 => ch!(|x, y| (x as i32 - y as i32).clamp(0, 255) as u8),
        // ADDSMOOTH: arg1 + arg2 - arg1*arg2.
        11 => ch!(|x, y| {
            let s = x as u16 + y as u16;
            let p = x as u16 * y as u16 / 255;
            s.saturating_sub(p).min(255) as u8
        }),
        12 => {
            ch!(|x, y| ((x as u16 * diff_a as u16 + y as u16 * (255 - diff_a as u16)) / 255) as u8)
        }
        13 => ch!(|x, y| ((x as u16 * tex_a as u16 + y as u16 * (255 - tex_a as u16)) / 255) as u8),
        _ => {
            tss_warn_op(op);
            ch!(|x, y| mul(x, y, 1))
        }
    }
}

/// The alpha pipe shares the D3DTOP_* table on single channels.
fn tss_alpha_op(op: u32, a1: u8, a2: u8, tex_a: u8, diff_a: u8) -> u8 {
    match op {
        1 | 3 => a2,
        2 => a1,
        4 => (a1 as u16 * a2 as u16 / 255) as u8,
        5 => (a1 as u32 * a2 as u32 * 2 / 255).min(255) as u8,
        6 => (a1 as u32 * a2 as u32 * 4 / 255).min(255) as u8,
        7 => (a1 as u16 + a2 as u16).min(255) as u8,
        8 => (a1 as i32 + a2 as i32 - 128).clamp(0, 255) as u8,
        9 => ((a1 as i32 + a2 as i32 - 128) * 2).clamp(0, 255) as u8,
        10 => (a1 as i32 - a2 as i32).clamp(0, 255) as u8,
        11 => {
            let s = a1 as u16 + a2 as u16;
            let p = a1 as u16 * a2 as u16 / 255;
            s.saturating_sub(p).min(255) as u8
        }
        12 => ((a1 as u16 * diff_a as u16 + a2 as u16 * (255 - diff_a as u16)) / 255) as u8,
        13 => ((a1 as u16 * tex_a as u16 + a2 as u16 * (255 - tex_a as u16)) / 255) as u8,
        _ => {
            tss_warn_op(op | 0x100);
            (a1 as u16 * a2 as u16 / 255) as u8
        }
    }
}

/// Clip the parameter range of segment (ax,ay)->(bx,by) to the
/// `[0, xmax] x [0, ymax]` rect (Liang-Barsky), returning the visible
/// `(t0, t1)` or `None` when the segment misses the rect entirely.
fn clip_segment_t(ax: f32, ay: f32, bx: f32, by: f32, xmax: f32, ymax: f32) -> Option<(f32, f32)> {
    let dx = bx - ax;
    let dy = by - ay;
    let mut t0 = 0.0f32;
    let mut t1 = 1.0f32;
    for (p, q) in [(-dx, ax), (dx, xmax - ax), (-dy, ay), (dy, ymax - ay)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
            continue;
        }
        let r = q / p;
        if p < 0.0 {
            if r > t1 {
                return None;
            }
            t0 = t0.max(r);
        } else {
            if r < t0 {
                return None;
            }
            t1 = t1.min(r);
        }
    }
    Some((t0, t1))
}

/// `IDirect3DDevice7::Draw(Indexed)PrimitiveStrided` hands the device a
/// `_D3DDRAWPRIMITIVESTRIDEDDATA` record — per-attribute streams with
/// their own pointers and strides instead of one packed vertex buffer.
/// Repack the FVF-declared fields into a contiguous buffer on the guest
/// heap so the shared rasterize path reads a normal vertex stream, then
/// free it after the draw. Returns INVALIDPARAMS when the descriptor or
/// a live stream falls outside guest memory.
#[allow(clippy::too_many_arguments)]
fn draw_strided(
    ctx: &mut Context,
    this: u32,
    dptPrimitiveType: u32,
    dwVertexTypeDesc: u32,
    lpVertexArray: u32,
    dwVertexCount: u32,
    lpwIndices: u32,
    dwIndexCount: u32,
) -> DD {
    // Descriptor layout: (ptr, stride) pairs for position, normal,
    // diffuse, specular, then eight texcoord pairs — 96 bytes total.
    if !crate::ddraw::ddraw::guest_range(ctx, lpVertexArray, 96) {
        return DD::ERR_INVALIDPARAMS;
    }
    let fvf = dwVertexTypeDesc;
    let size = vertex_size(fvf);
    if dwVertexCount == 0 || size == 0 {
        return DD::OK;
    }
    let rd = |o: u32| ctx.memory.read::<u32>(lpVertexArray + o);
    let tex = |i: u32| (rd(32 + i * 4), rd(64 + i * 4));
    // Field plan in FVF stream order: (packed bytes, bytes copied from
    // the stream, stream (ptr, stride)). Fields with no strided source
    // — LASTBETA, PSIZE, XYZB weights — stay zeroed.
    let mut fields: Vec<(u32, u32, (u32, u32))> = Vec::new();
    let (pos_packed, pos_copy) = match fvf & 0x400E {
        0x004 | 0x4002 => (16, 16), // XYZRHW/XYZW carry four position floats
        n @ (0x006..=0x00e) => (16 + ((n - 0x006) / 2) * 4, 12),
        _ => (12, 12),
    };
    fields.push((pos_packed, pos_copy, (rd(0), rd(4))));
    if fvf & 0x1000 != 0 || fvf & 0x8000 != 0 {
        fields.push((4, 0, (0, 0)));
    }
    if fvf & 0x010 != 0 {
        fields.push((12, 12, (rd(8), rd(12))));
    }
    if fvf & 0x020 != 0 {
        fields.push((4, 0, (0, 0)));
    }
    if fvf & 0x040 != 0 {
        fields.push((4, 4, (rd(16), rd(20))));
    }
    if fvf & 0x080 != 0 {
        fields.push((4, 4, (rd(24), rd(28))));
    }
    for i in 0..((fvf & 0x0F00) >> 8) {
        let floats = [2, 3, 4, 1][((fvf >> (16 + i * 2)) & 3) as usize];
        fields.push((floats * 4, floats * 4, tex(i)));
    }
    debug_assert_eq!(fields.iter().map(|f| f.0).sum::<u32>(), size);
    // Validate every live stream's span before reading it.
    for &(_, copy, (p, s)) in &fields {
        if p == 0 || copy == 0 {
            continue;
        }
        let Some(span) = (dwVertexCount - 1)
            .checked_mul(s)
            .and_then(|v| v.checked_add(copy))
        else {
            return DD::ERR_INVALIDPARAMS;
        };
        if !crate::ddraw::ddraw::guest_range(ctx, p, span) {
            return DD::ERR_INVALIDPARAMS;
        }
    }
    let Some(bytes) = dwVertexCount.checked_mul(size) else {
        return DD::ERR_INVALIDPARAMS;
    };
    let Some(buf) = kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, bytes)
    else {
        return DD::ERR_OUTOFMEMORY;
    };
    for i in 0..dwVertexCount {
        let mut out = buf + i * size;
        for &(packed, copy, (p, s)) in &fields {
            let src = p.wrapping_add(i.saturating_mul(s));
            for w in 0..packed / 4 {
                let v = if w * 4 < copy && p != 0 {
                    ctx.memory.read::<u32>(src + w * 4)
                } else {
                    0
                };
                ctx.memory.write::<u32>(out + w * 4, v);
            }
            out += packed;
        }
    }
    rasterize(
        ctx,
        this,
        dptPrimitiveType,
        fvf,
        buf,
        dwVertexCount,
        lpwIndices,
        dwIndexCount,
    );
    kernel32::lock().process_heap.free(&mut ctx.memory, buf);
    DD::OK
}

/// The resolved draw-call inputs the pixel loops need: render target and
/// z-buffer addresses, bound texture, filter and blend state, transform
/// and lighting. One snapshot lives in each queued `DrawCmd`.
#[derive(Default, Clone, PartialEq)]
struct RastTargets {
    rt_surface: u32,
    rt_addr: u32,
    rt_width: u32,
    rt_height: u32,
    rt_bpp: u32,
    tex_addr: u32,
    tex_width: u32,
    tex_height: u32,
    tex_bpp: u32,
    tex_fmt: u8,
    mag_filter: u32,
    min_filter: u32,
    // (pixels, width, height) for each filled sub-level past the base.
    // Arc-shared: the snapshot cache hands out clones per draw, and an
    // Arc clone is an atomic bump instead of a Vec re-alloc.
    tex_mips: Arc<[(u32, u32, u32)]>,
    zbuf_addr: u32,
    zbuf_width: u32,
    zbuf_height: u32,
    zbuf_bpp: u32,
    zbuf_mask: u32,
    cull: u32,
    zenable: u32,
    zwrite: u32,
    zfunc: u32,
    alpha_blend: u32,
    src_blend: u32,
    dst_blend: u32,
    alpha_test: u32,
    alpha_func: u32,
    alpha_ref: u32,
    flat_shade: bool,
    fog_rgb: (u8, u8, u8),
    fog_start: f32,
    fog_end: f32,
    fog_linear: bool,
    color_op: u32,
    color_arg1: u32,
    color_arg2: u32,
    alpha_op: u32,
    alpha_arg1: u32,
    alpha_arg2: u32,
    tex_mod_diff: bool,
    uses_specular: bool,
    tfactor: u32,
    dither: bool,
    tex_matrix: Option<[f32; 16]>,
    addr_u: u32,
    addr_v: u32,
    mvp: [f32; 16],
    vp: (f32, f32, f32, f32, f32, f32, bool),
    lighting: Option<Lighting>,
}

/// A queued uniform fill — a deferred `IDirect3DDevice7::Clear`. Each job
/// covers one surface's pixel range and renders class-partitioned rows
/// like a draw, so the fill stays ordered between the queued draws it
/// sits among.
struct FillJob {
    /// Pixel base, row pitch, covered-row byte width, row count.
    addr: u32,
    pitch: u32,
    row_bytes: u32,
    rows: u32,
    /// Absolute destination row index of covered row 0 — the class key
    /// is `(row0 + y) % PLAN_MOD` so partial-surface writes align with
    /// draws, which bucket rows by absolute residue.
    row0: u32,
    mode: FillMode,
}

#[derive(Clone, Copy)]
enum FillMode {
    /// Repeat `pat[..plen]` — a plain pattern memset.
    Pat { pat: [u8; 8], plen: u32 },
    /// `(cur & !mask) | val` per `bpp`-byte element — a depth fill that
    /// preserves non-depth fields (e.g. a stencil byte).
    Masked { val: u32, mask: u32, bpp: u32 },
    /// Row copy from a same-format source — the deferred surface blit.
    /// `key` is an inclusive src pixel-value range to skip (the
    /// DDBLTFAST_SRCCOLORKEY transparent color); pixels in range leave
    /// the destination untouched. Class order preserves blit-vs-draw
    /// ordering exactly like a fill. `src_row0` is the source's absolute
    /// first row — the read is class-ordered against writes when it
    /// shares `row0`'s residue mod PLAN_MOD.
    Copy {
        src: u32,
        src_row0: u32,
        src_pitch: u32,
        bpp: u32,
        key: Option<(u32, u32)>,
    },
}

/// A deferred present: a queued command that copies the back buffer's
/// pixels into a host-side `Stage`. Like a deferred Clear, each residue
/// class copies only its own scanlines (`y ≡ slot`), so the queue's
/// per-class submission order places the copy after every earlier
/// command's writes to those rows and before every later command's —
/// the stage holds a complete, untorn frame with no extra locking.
pub(crate) struct CopyJob {
    /// Guest pixel base of the back buffer at enqueue time.
    addr: u32,
    /// Guest bytes per scanline.
    pitch: u32,
    /// Pixel bytes per scanline written into the stage.
    row_bytes: u32,
    /// Scanline count.
    rows: u32,
    /// The flip sequence this copy presents as.
    frame: u64,
    stage: &'static Stage,
}

/// One deferred-frame staging buffer. Workers write `buf`
/// class-strided; the emulation thread reads it only after `ready`
/// publishes a frame (Release/Acquire on `done` orders the row writes).
pub(crate) struct Stage {
    /// Raw guest-format pixels, `rows * row_bytes` bytes.
    pub(crate) buf: Mutex<Vec<AtomicU8>>,
    /// Residue classes that finished their slice of the in-flight copy;
    /// the copy is complete when this reaches PLAN_MOD (or 1 on the
    /// serial path).
    done: AtomicU32,
    /// Flip number whose copy is filling `buf` right now — 0 when the
    /// slot is free for the next enqueue.
    busy: AtomicU64,
    /// Flip number whose complete pixels `buf` currently holds.
    ready: AtomicU64,
    /// Geometry of the frame `ready` names — the presenter skips a
    /// stage whose size no longer matches the live back buffer.
    stage_rows: AtomicU32,
    stage_row_bytes: AtomicU32,
}

/// Deferred-present staging ring. A slot still `busy` at enqueue means
/// its copy is still mid-queue — the enqueue takes another free slot,
/// and a fully busy ring skips that flip's copy (the deferred path owns
/// the flip regardless, so no synchronous drain ever results). The copy
/// command lands behind the whole outstanding backlog, so the ring's
/// depth bounds how much pipeline lag deferral absorbs before the
/// presented rate simply becomes the copy completion rate.
static STAGES: LazyLock<[Stage; 6]> = LazyLock::new(|| {
    std::array::from_fn(|_| Stage {
        buf: Mutex::new(Vec::new()),
        done: AtomicU32::new(0),
        busy: AtomicU64::new(0),
        ready: AtomicU64::new(0),
        stage_rows: AtomicU32::new(0),
        stage_row_bytes: AtomicU32::new(0),
    })
});

/// The highest frame number already handed to the presenter.
static DEFER_PRESENTED: AtomicU64 = AtomicU64::new(0);

/// THESEUS_FLUSH_STATS diagnostics: successful deferred enqueues vs
/// busy-slot fallbacks, plus queue/channel depth at enqueue time.
static DEFER_OK: AtomicU64 = AtomicU64::new(0);
static DEFER_BUSY: AtomicU64 = AtomicU64::new(0);
static DEFER_QLEN: AtomicU64 = AtomicU64::new(0);
static DEFER_PEND: AtomicU64 = AtomicU64::new(0);

/// THESEUS_FLUSH_STATS diagnostics: enqueue rejections by reason and
/// take misses. Backpressure needs no miss-based shutoff: a saturated
/// pipeline leaves every stage `busy`, and the enqueue-side busy check
/// already falls back to a synchronous drain. A take that misses while
/// copies are still in flight is latency, not deadlock — the stages
/// complete and get taken once the queue drains past them.
static DEFER_EARLY: AtomicU64 = AtomicU64::new(0);
static DEFER_MISS: AtomicU64 = AtomicU64::new(0);
static DEFER_STALE: AtomicU64 = AtomicU64::new(0);

/// THESEUS_FLUSH_STATS diagnostics: submit_fill calls vs hazard flushes —
/// the submitter-side drain that bypasses `flush_raster_at`'s table.
static FILL_CALLS: AtomicU64 = AtomicU64::new(0);
static FILL_HAZ: AtomicU64 = AtomicU64::new(0);
/// Same, split by job kind: deferred blits (`FillMode::Copy`) vs Clear
/// fills — tells which guest API drives the submitter drain.
static FILL_HAZ_COPY: AtomicU64 = AtomicU64::new(0);
static FILL_HAZ_W: AtomicU64 = AtomicU64::new(0);
static FILL_HAZ_R: AtomicU64 = AtomicU64::new(0);

/// Group tri indices by residue class: `cls_tris[cls_off[s]..cls_off[s+1]]`
/// lists the tris whose `class_mask` covers class s, in submission order.
/// A claimed class then walks only its bucket instead of scanning the
/// whole list to reject ~31/32 of it.
fn bucket_tris(tris: &[TriSetup], mut cls_tris: Vec<u32>) -> (Vec<u32>, [u32; PLAN_MOD + 1]) {
    let mut cnt = [0u32; PLAN_MOD];
    for t in tris {
        let mut m = t.class_mask;
        while m != 0 {
            cnt[m.trailing_zeros() as usize] += 1;
            m &= m - 1;
        }
    }
    let mut cls_off = [0u32; PLAN_MOD + 1];
    for s in 0..PLAN_MOD {
        cls_off[s + 1] = cls_off[s] + cnt[s];
    }
    cls_tris.clear();
    cls_tris.resize(cls_off[PLAN_MOD] as usize, 0);
    let mut cur = cls_off;
    for (i, t) in tris.iter().enumerate() {
        let mut m = t.class_mask;
        while m != 0 {
            let s = m.trailing_zeros() as usize;
            cls_tris[cur[s] as usize] = i as u32;
            cur[s] += 1;
            m &= m - 1;
        }
    }
    (cls_tris, cls_off)
}

/// One materialized draw call in the deferred raster queue. Vertices and
/// render state are snapshotted at enqueue because the guest can reuse its
/// buffers and reprogram the device before the queue drains.
struct DrawCmd {
    prim: u32,
    fvf: u32,
    vcount: u32,
    // Kept inline: the raster kernels read `t` fields per span — an
    // Arc indirection here measurably slowed the kernel prologue.
    t: RastTargets,
    zbuf_addr: u32,
    zbuf_mask: u32,
    zstride: u32,
    stride: u32,
    tris: Vec<TriSetup>,
    seg_verts: Vec<[RhwVertex; 2]>,
    /// Tri indices grouped by residue class — see `bucket_tris`.
    cls_tris: Vec<u32>,
    cls_off: [u32; PLAN_MOD + 1],
    /// Present instead of geometry for a deferred Clear.
    fill: Option<Vec<FillJob>>,
    /// Present instead of geometry for a deferred-present back-buffer
    /// copy — the class-strided snapshot a Flip presents one frame late.
    copy: Option<CopyJob>,
    /// Screen-space row range over every vertex, clamped the same way the
    /// per-triangle test clamps — a residue class with no scanline inside
    /// skips the whole command without scanning its vertex list.
    min_y: i32,
    max_y: i32,
    pixels_written: AtomicU32,
    last_color: AtomicU32,
    probe_hit: AtomicBool,
    probe_miss: AtomicBool,
}

/// Per-draw scratch buffers reused across `rasterize` calls — the index
/// stream, primitive index lists, and the fetched vertex copies are all
/// per-call temporaries that used to allocate fresh every draw.
#[derive(Default)]
struct DrawScratch {
    tris: Vec<[u32; 3]>,
    segs: Vec<[u32; 2]>,
    cbuf: Vec<ClipVertex>,
    vbuf: Vec<RhwVertex>,
    /// Candidate vertex triples before the per-tri setup filters out
    /// degenerate and culled geometry.
    tri_verts: Vec<[RhwVertex; 3]>,
}

thread_local! {
    /// Draw-side buffer recycling. `rasterize` (producer) and the flush
    /// reclaim path both run on the emulation thread, so a plain
    /// thread-local `RefCell` is enough — no locking.
    static DRAW_SCRATCH: RefCell<DrawScratch> = RefCell::new(DrawScratch::default());
    /// `tris`/`seg_verts` buffers move into the DrawCmd and come
    /// back when `flush_raster` reclaims it.
    static TRI_VERT_POOL: RefCell<Vec<Vec<TriSetup>>> = const { RefCell::new(Vec::new()) };
    static SEG_VERT_POOL: RefCell<Vec<Vec<[RhwVertex; 2]>>> = const { RefCell::new(Vec::new()) };
    /// Same recycling for the per-push class bucket list and the
    /// per-draw mip span list — both die at flush reclaim.
    static CLS_POOL: RefCell<Vec<Vec<u32>>> = const { RefCell::new(Vec::new()) };
    static MIP_POOL: RefCell<Vec<Vec<(u32, u32, u32)>>> = const { RefCell::new(Vec::new()) };
    /// The newest queued draw, held back one submission so a following
    /// draw with identical render state can merge into it instead of
    /// paying the per-command queue cost (~54% of in-race draws merge).
    /// Every drain point must close it via `close_pending` first — the
    /// pending command's hazard spans are registered when it's built,
    /// so visibility checks see it even while it sits here.
    static PENDING_DRAW: RefCell<Option<DrawCmd>> = const { RefCell::new(None) };
    /// Accumulated (write, read) spans of the pending fill command —
    /// lets a merging fill check disjointness without rescanning the
    /// job list. Consulted only while PENDING_DRAW holds a fill; spans
    /// dedupe on insert so the lists stay surface-count-sized.
    static PENDING_FILL_SPANS: RefCell<CmdSpans> =
        const { RefCell::new((Vec::new(), Vec::new())) };
}

/// Bound on how many buffers each pool keeps — a flush usually drains a
/// whole batch, so this only needs to cover the largest in-flight draw
/// count (~120 seen per drain in-race). A buffer holding more than
/// POOL_ELEM_CAP elements is dropped instead so one pathological draw
/// can't pin megabytes in the pool.
const VERT_POOL_CAP: usize = 256;
const POOL_ELEM_CAP: usize = 512;

/// The command-level row range uses the same clamping the per-triangle
/// test applies so the residue-class early-out skips exactly the classes
/// with no scanline in the draw.
fn row_range(tris: &[TriSetup], seg_verts: &[[RhwVertex; 2]], rt_height: u32) -> (i32, i32) {
    let mut lo = i32::MAX;
    let mut hi = i32::MIN;
    for tri in tris {
        lo = lo.min(tri.min_y);
        hi = hi.max(tri.max_y);
    }
    for [a, b] in seg_verts {
        lo = lo.min(
            (a.y.min(b.y).floor().max(0.0) as i32)
                .min(rt_height as i32)
                .max(0),
        );
        hi = hi.max((a.y.max(b.y).ceil() as i32).min(rt_height as i32));
    }
    (lo.min(rt_height as i32).max(0), hi.min(rt_height as i32))
}

/// Texel-space uv derivatives for the mip/filter choice: (du, dv, duw,
/// dvw, dw), each a (d/dx, d/dy) pair.
type UvGrad = ((f32, f32), (f32, f32), (f32, f32), (f32, f32), (f32, f32));

/// One triangle's class-invariant raster setup — every value the row
/// walk and pixel loop read that depends only on the three vertices and
/// the render target snapshot. Computed once at enqueue so a residue
/// class claim doesn't re-derive it; degenerate and culled triangles
/// produce `None` and are never stored.
struct TriSetup {
    a: RhwVertex,
    b: RhwVertex,
    c: RhwVertex,
    min_y: i32,
    max_y: i32,
    /// Bit `s` set iff residue class `s` owns a scanline in
    /// [min_y, max_y) — precomputed so a claimed class skips a tri with
    /// one bit test instead of the modular first-row solve.
    class_mask: u32,
    min_x: i32,
    max_x: i32,
    area: f32,
    inv_area: f32,
    dw0dx: f32,
    dw0dy: f32,
    dw1dx: f32,
    dw1dy: f32,
    w0_const: f32,
    w1_const: f32,
    // (w_const + 0.5*dw_dx, dw_dy, 1/dw_dx) per bound direction.
    blo: [(f32, f32, f32); 3],
    nlo: usize,
    bhi: [(f32, f32, f32); 3],
    nhi: usize,
    // x-independent constraints: (sgn*w_const, sgn*dw_dy).
    flat: [(f32, f32); 3],
    nfl: usize,
    uv_grad: Option<UvGrad>,
    const_w: f32,
    uniform_w: bool,
    tri_tex: Option<(u32, u32, u32, bool)>,
    /// rho under the affine-only approximation, for the NEON span.
    rho_aff: f32,
    g_wsum: f32,
    g_uw: f32,
    g_vw: f32,
    g_u: f32,
    g_v: f32,
    g_diff: (f32, f32, f32, f32),
    dva: (f32, f32, f32, f32),
    dvb: (f32, f32, f32, f32),
    dvc: (f32, f32, f32, f32),
}

/// Derive one triangle's raster setup; `None` when the triangle is
/// degenerate or culled. Pure function of the vertices and the target
/// snapshot, so enqueue-time and drain-time evaluation agree bitwise.
fn tri_setup(a: RhwVertex, b: RhwVertex, c: RhwVertex, t: &RastTargets) -> Option<TriSetup> {
    let min_y = a.y.min(b.y).min(c.y).floor().max(0.0) as i32;
    let max_y = a.y.max(b.y).max(c.y).ceil() as i32;
    let min_y = min_y.min(t.rt_height as i32).max(0);
    let max_y = max_y.min(t.rt_height as i32);
    // Class s's first in-range row is min_y + ((s - min_y) mod PLAN_MOD);
    // it exists iff that offset is below the tri height — i.e. class s is
    // among the h consecutive classes starting at min_y mod PLAN_MOD.
    let tri_h = max_y - min_y;
    let class_mask = if tri_h >= PLAN_MOD as i32 {
        u32::MAX
    } else if tri_h <= 0 {
        0
    } else {
        ((1u32 << tri_h) - 1).rotate_left((min_y & (PLAN_MOD as i32 - 1)) as u32)
    };

    // Triangle area in screen space; in the y-down convention a positive
    // signed area is the clockwise (front) face.
    let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    if area == 0.0 {
        return None;
    }
    match t.cull {
        D3DCULL_CW if area > 0.0 => return None,
        D3DCULL_CCW if area < 0.0 => return None,
        _ => {}
    }

    let min_x = a.x.min(b.x).min(c.x).floor().max(0.0) as i32;
    let max_x = a.x.max(b.x).max(c.x).ceil() as i32;
    let min_x = min_x.min(t.rt_width as i32).max(0);
    let max_x = max_x.min(t.rt_width as i32);

    let dw0dx = b.y - c.y;
    let dw0dy = c.x - b.x;
    let dw1dx = c.y - a.y;
    let dw1dy = a.x - c.x;
    let w0_const = b.x * c.y - c.x * b.y;
    let w1_const = c.x * a.y - a.x * c.y;
    let inv_area = 1.0 / area;

    let sgn = if area >= 0.0 { 1.0f32 } else { -1.0 };
    let dw2dx = -(dw0dx + dw1dx);
    let dw2dy = -(dw0dy + dw1dy);
    let w2_const = area - w0_const - w1_const;
    let mut blo = [(0.0f32, 0.0f32, 0.0f32); 3];
    let mut bhi = [(0.0f32, 0.0f32, 0.0f32); 3];
    let mut flat = [(0.0f32, 0.0f32); 3];
    let (mut nlo, mut nhi, mut nfl) = (0usize, 0usize, 0usize);
    for &(wc, ddx, ddy) in &[
        (w0_const, dw0dx, dw0dy),
        (w1_const, dw1dx, dw1dy),
        (w2_const, dw2dx, dw2dy),
    ] {
        if ddx == 0.0 {
            flat[nfl] = (sgn * wc, sgn * ddy);
            nfl += 1;
        } else {
            let b = (wc + 0.5 * ddx, ddy, 1.0 / ddx);
            if sgn * ddx > 0.0 {
                blo[nlo] = b;
                nlo += 1;
            } else {
                bhi[nhi] = b;
                nhi += 1;
            }
        }
    }

    let uv_grad =
        if t.tex_addr != 0 && (!t.tex_mips.is_empty() || t.min_filter == 2 || t.mag_filter == 2) {
            let g = |pa: f32, pb: f32, pc: f32| {
                (
                    inv_area * (dw0dx * (pa - pc) + dw1dx * (pb - pc)),
                    inv_area * (dw0dy * (pa - pc) + dw1dy * (pb - pc)),
                )
            };
            Some((
                g(a.u, b.u, c.u),
                g(a.v, b.v, c.v),
                g(a.u_w, b.u_w, c.u_w),
                g(a.v_w, b.v_w, c.v_w),
                g(a.w, b.w, c.w),
            ))
        } else {
            None
        };

    let grad = |pa: f32, pb: f32, pc: f32| inv_area * (dw0dx * (pa - pc) + dw1dx * (pb - pc));
    let (g_wsum, g_uw, g_vw, g_u, g_v) = (
        grad(a.w, b.w, c.w),
        grad(a.u_w, b.u_w, c.u_w),
        grad(a.v_w, b.v_w, c.v_w),
        grad(a.u, b.u, c.u),
        grad(a.v, b.v, c.v),
    );
    let const_w = if a.w == b.w && b.w == c.w && a.w != 0.0 {
        1.0 / a.w
    } else {
        0.0
    };
    let uniform_w = a.w == b.w && b.w == c.w;
    let base_level = (t.tex_addr, t.tex_width, t.tex_height);
    let tri_tex = if t.tex_addr != 0 {
        if t.tex_mips.is_empty() && t.min_filter == t.mag_filter {
            Some(mip_pick(t, base_level, 0.0))
        } else if uniform_w {
            let rho = uv_grad.map_or(0.0, |(du, dv, duw, dvw, _dw)| {
                let (tw, th) = (t.tex_width as f32, t.tex_height as f32);
                if const_w != 0.0 {
                    (duw.0 * const_w * tw)
                        .abs()
                        .max((dvw.0 * const_w * th).abs())
                        .max((duw.1 * const_w * tw).abs())
                        .max((dvw.1 * const_w * th).abs())
                } else {
                    (du.0 * tw)
                        .abs()
                        .max((dv.0 * th).abs())
                        .max((du.1 * tw).abs())
                        .max((dv.1 * th).abs())
                }
            });
            Some(mip_pick(t, base_level, rho))
        } else {
            None
        }
    } else {
        None
    };
    let rho_aff = uv_grad.map_or(0.0, |(du, dv, _, _, _)| {
        let (tw, th) = (t.tex_width as f32, t.tex_height as f32);
        (du.0 * tw)
            .abs()
            .max((dv.0 * th).abs())
            .max((du.1 * tw).abs())
            .max((dv.1 * th).abs())
    });

    let dch = |d: u32| {
        (
            ((d >> 16) & 0xff) as f32,
            ((d >> 8) & 0xff) as f32,
            (d & 0xff) as f32,
            (d >> 24) as f32,
        )
    };
    let (dva, dvb, dvc) = (dch(a.diffuse), dch(b.diffuse), dch(c.diffuse));
    let g_diff = (
        grad(dva.0, dvb.0, dvc.0),
        grad(dva.1, dvb.1, dvc.1),
        grad(dva.2, dvb.2, dvc.2),
        grad(dva.3, dvb.3, dvc.3),
    );

    Some(TriSetup {
        a,
        b,
        c,
        min_y,
        max_y,
        class_mask,
        min_x,
        max_x,
        area,
        inv_area,
        dw0dx,
        dw0dy,
        dw1dx,
        dw1dy,
        w0_const,
        w1_const,
        blo,
        nlo,
        bhi,
        nhi,
        flat,
        nfl,
        uv_grad,
        const_w,
        uniform_w,
        tri_tex,
        rho_aff,
        g_wsum,
        g_uw,
        g_vw,
        g_u,
        g_v,
        g_diff,
        dva,
        dvb,
        dvc,
    })
}

fn rasterize(
    ctx: &mut Context,
    this: u32,
    dptPrimitiveType: u32,
    dwVertexTypeDesc: u32,
    lpvVertices: u32,
    dwVertexCount: u32,
    lpwIndices: u32,
    dwIndexCount: u32,
) {
    // The race loop submits pre-transformed XYZRHW geometry under the
    // software device and untransformed pre-lit XYZ under HWTNL; both
    // reduce to the same RHW rasterization after the vertex read.
    if !(2..=6).contains(&dptPrimitiveType)
        || (dwVertexTypeDesc != 0x1c4 && !fvf_transformable(dwVertexTypeDesc))
    {
        // A skipped vertex format is a real rendering gap, so surface each
        // distinct (prim, fvf) combination once at warn instead of only at
        // debug.
        static SKIP_SEEN: std::sync::Mutex<Option<std::collections::HashSet<(u32, u32)>>> =
            std::sync::Mutex::new(None);
        if SKIP_SEEN
            .lock()
            .unwrap()
            .get_or_insert_with(Default::default)
            .insert((dptPrimitiveType, dwVertexTypeDesc))
        {
            log::warn!(
                "rasterize: skip prim={} fvf={:#x} verts={} (unsupported)",
                dptPrimitiveType,
                dwVertexTypeDesc,
                dwVertexCount
            );
        }
        return;
    }

    let t = 'targets: {
        let mut devices = d3d_state().devices.borrow_mut();
        let Some(device) = devices.get_mut(&this) else {
            return;
        };
        // The snapshot is a pure function of epoch-covered inputs plus
        // the (texture, render-target) key, so an unchanged epoch means a
        // matching entry is byte-identical to a rebuild — same-key draws
        // clone it instead.
        let epoch = RAST_EPOCH.load(Ordering::Relaxed);
        let cache_key = (device.texture(0), device.render_target);
        if let Some((e, cached)) = device.targets_cache.get(&cache_key)
            && *e == epoch
        {
            // Arc-shared: a hit costs a refcount bump, and the target it
            // rides through the producer channel as one pointer.
            break 'targets cached.clone();
        }
        let rt_surface_key = device.render_target;
        let tex = device.texture(0);
        let render_state = |state: u32| device.render_state(state);
        // D3D7 defaults: cull CCW; z test on, writes on, less-or-equal.
        let cull = render_state(D3DRENDERSTATE_CULLMODE);
        let zenable = render_state(D3DRENDERSTATE_ZENABLE);
        let zwrite = render_state(D3DRENDERSTATE_ZWRITEENABLE);
        let zfunc = render_state(D3DRENDERSTATE_ZFUNC);
        // D3D7 defaults: no blending, src=ONE dst=ZERO.
        let alpha_blend = render_state(D3DRENDERSTATE_ALPHABLENDENABLE);
        let src_blend = render_state(D3DRENDERSTATE_SRCBLEND);
        let dst_blend = render_state(D3DRENDERSTATE_DESTBLEND);
        // Alpha test defaults: disabled, ALWAYS(8), ref 0.
        let alpha_test = render_state(D3DRENDERSTATE_ALPHATESTENABLE);
        let alpha_func = render_state(D3DRENDERSTATE_ALPHAFUNC);
        let alpha_ref = render_state(D3DRENDERSTATE_ALPHAREF);
        let shade_mode = render_state(D3DRENDERSTATE_SHADEMODE);
        let flat_shade = shade_mode == D3DSHADE_FLAT;

        // Linear fog only when the app turns FOGENABLE on — the mode, color,
        // and range can all be configured while fog stays off, and D3D7
        // defaults FOGENABLE to 0.  FOGSTART/FOGEND are stored as u32 bit
        // patterns of an f32.
        let fog_enable = render_state(D3DRENDERSTATE_FOGENABLE);
        let fog_color = render_state(D3DRENDERSTATE_FOGCOLOR);
        let fog_start = f32::from_bits(render_state(D3DRENDERSTATE_FOGSTART));
        let fog_end = f32::from_bits(render_state(D3DRENDERSTATE_FOGEND));
        let fog_vertex_mode = render_state(D3DRENDERSTATE_FOGVERTEXMODE);
        let fog_linear = fog_enable != 0 && fog_vertex_mode == D3DFOG_LINEAR && fog_start < fog_end;

        let surfs = state().surf.borrow();
        let rt_surf = surfs.get(&rt_surface_key).cloned();
        let tex_surf = surfs.get(&tex).cloned();
        drop(surfs);

        // Classify the texture's channel masks so alpha-bearing formats
        // decode properly instead of being read as opaque 565. Formats
        // outside the recognized set log once per texture so unusual
        // guest-declared masks are visible instead of silently decoding
        // as 565.
        let tex_fmt = tex_surf
            .as_ref()
            .map(|s| {
                let pf = &s.borrow().pixel_format;
                if pf.dwRGBAlphaBitMask == 0x8000 && pf.dwRBitMask == 0x7c00 {
                    TEXFMT_A1R5G5B5
                } else if pf.dwRGBAlphaBitMask == 0xf000 && pf.dwRBitMask == 0x0f00 {
                    TEXFMT_A4R4G4B4
                } else if pf.dwRBitMask == 0xf800
                    && pf.dwGBitMask == 0x07e0
                    && pf.dwBBitMask == 0x001f
                    && pf.dwRGBAlphaBitMask == 0
                {
                    TEXFMT_RGB565
                } else {
                    TEXFMT_OTHER
                }
            })
            .unwrap_or(TEXFMT_RGB565);

        let Some(rt_surf) = rt_surf else {
            log::debug!(
                "rasterize: skip prim={} - no render target surface {rt_surface_key:#x}",
                dptPrimitiveType
            );
            return;
        };
        let rt = rt_surf.borrow();
        let (rt_w, rt_h, rt_bpp) = (rt.width, rt.height, rt.bytes_per_pixel);
        // The z-buffer rides along as an attached DDSCAPS_ZBUFFER surface.
        let zbuf_surf = rt
            .attachments
            .iter()
            .find(|s| s.borrow().caps.dwCaps.contains(DDSCAPS::ZBUFFER))
            .cloned();

        let (tex_w, tex_h, tex_bpp, tex_addr) = if let Some(ref s) = tex_surf {
            let s_borrow = s.borrow();
            let (w, h, bpp) = (s_borrow.width, s_borrow.height, s_borrow.bytes_per_pixel);
            if s_borrow.pixels.is_none() && d3d_state().unwritten_textures.borrow_mut().insert(tex)
            {
                log::debug!("rasterize: texture {tex:#x} ({w}x{h}) was never locked or blitted");
            }
            if tex_fmt == TEXFMT_OTHER && d3d_state().odd_textures.borrow_mut().insert(tex) {
                let pf = &s_borrow.pixel_format;
                log::debug!(
                    "rasterize: texture {tex:#x} ({w}x{h}) has unrecognized pixel format flags={:#x} fourcc={:#x} rgb={} r={:#x} g={:#x} b={:#x} a={:#x}",
                    pf.dwFlags,
                    pf.dwFourCC,
                    pf.dwRGBBitCount,
                    pf.dwRBitMask,
                    pf.dwGBitMask,
                    pf.dwBBitMask,
                    pf.dwRGBAlphaBitMask,
                );
            }
            let pixels_addr = s_borrow.pixels;
            drop(s_borrow);
            // THESEUS_TEX_DUMP=<dir> writes each bound texture's pixel data
            // once as a PPM, for diagnosing what the rasterizer samples.
            if let (Some(addr), Some(dir)) = (pixels_addr, ENV_KNOBS.tex_dump.as_deref())
                && bpp == 2
                && d3d_state().dumped_textures.borrow_mut().insert(tex)
            {
                let path = format!("{dir}/tex_{tex:08x}.ppm");
                let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
                // A second dump decodes the same words as RGB565: a region
                // that is coherent here but noise in the declared format was
                // written in a different layout than the surface reports.
                // A third writes the alpha channel as grayscale.
                let mut raw = format!("P6\n{w} {h}\n255\n").into_bytes();
                let mut alpha = format!("P6\n{w} {h}\n255\n").into_bytes();
                for i in 0..(w * h) {
                    let p = ctx.memory.read::<u16>(addr + i * 2);
                    let (r, g, b, a) = decode_texel(p, tex_fmt);
                    out.push(r);
                    out.push(g);
                    out.push(b);
                    alpha.push(a);
                    alpha.push(a);
                    alpha.push(a);
                    let (r, g, b, _a) = decode_texel(p, TEXFMT_RGB565);
                    raw.push(r);
                    raw.push(g);
                    raw.push(b);
                }
                let _ = std::fs::write(&path, out);
                let _ = std::fs::write(format!("{dir}/tex_{tex:08x}_565.ppm"), raw);
                let _ = std::fs::write(format!("{dir}/tex_{tex:08x}_a.ppm"), alpha);
            }
            let addr = s.borrow_mut().lock(&mut ctx.memory).unwrap_or(0);
            (w, h, bpp, addr)
        } else {
            (0, 0, 0, 0)
        };

        // Mip sub-levels that the game actually filled (pixels present).
        // D3DTSS_MIPFILTER = 18; an explicit D3DTFP_NONE(1) disables mips.
        let tex_mips = if let Some(tex) = &tex_surf
            && device.tss(0, 18).unwrap_or(0) != 1
        {
            let mut levels = MIP_POOL.with(|p| p.borrow_mut().pop()).unwrap_or_default();
            for att in &tex.borrow().attachments {
                let l = att.borrow();
                if !l.caps.dwCaps.contains(DDSCAPS::MIPMAP) {
                    continue;
                }
                match l.pixels {
                    Some(p) => levels.push((p, l.width, l.height)),
                    None => break, // a hole in the chain ends it
                }
            }
            Arc::from(levels)
        } else {
            Arc::default()
        };

        // Texture-stage filters: D3DTSS_MAGFILTER=16, MINFILTER=17 —
        // D3DTFG_POINT(1) by default.
        let tss = |s: u32| device.tss(0, s).unwrap_or(1);
        let mag_filter = tss(16);
        let min_filter = tss(17);

        // Stage-0 operator pipeline (D3DTSS_COLOROP/ALPHAOP and their
        // D3DTA_* arguments). D3D7 defaults: color MODULATE(TEX, CURRENT),
        // alpha SELECTARG1(TEXTURE); CURRENT is the vertex color here.
        let tss_op = |s: u32, d: u32| device.tss(0, s).unwrap_or(d);
        let color_op = tss_op(1, 4);
        let color_arg1 = tss_op(2, 2);
        let color_arg2 = tss_op(3, 1);
        let alpha_op = tss_op(4, 2);
        let alpha_arg1 = tss_op(5, 2);
        let alpha_arg2 = tss_op(6, 1);
        // D3DTA_* selectors outside the modelled set (TEMP etc.) resolve to
        // TEXTURE per pixel; report each once here rather than per pixel.
        for arg in [color_arg1, color_arg2, alpha_arg1, alpha_arg2] {
            let sel = arg & 0xf;
            if sel > 4
                && WARNED_TSS_ARGS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(sel)
            {
                log::warn!("unhandled D3DTA_* arg {sel} - treated as TEXTURE");
            }
        }
        // The config MM2 programs for nearly every draw — color and alpha
        // both MODULATE(TEXTURE, DIFFUSE) with unmodified args — collapses
        // to four channel multiplies per pixel, so flag it once at draw
        // time. DIFFUSE and CURRENT both mean the vertex color on stage 0.
        let plain_diff = |a: u32| a == 0 || a == 1;
        let tex_mod_diff = color_op == 4
            && color_arg1 == 2
            && plain_diff(color_arg2)
            && alpha_op == 4
            && alpha_arg1 == 2
            && plain_diff(alpha_arg2);
        // The specular lerp only matters when an arg selects D3DTA_SPECULAR.
        let uses_specular = [color_arg1, color_arg2, alpha_arg1, alpha_arg2]
            .iter()
            .any(|a| a & 0xf == 4);
        // D3DRENDERSTATE_TEXTUREFACTOR = 160, defaults to opaque white.
        let tfactor = device.render_state(160);

        // D3DRENDERSTATE_DITHERENABLE = 26 (off unless the game asks for it)
        // and D3DTSS_TEXTURETRANSFORMFLAGS = 24 with D3DTS_TEXTURE0 = 16:
        // when the flags are nonzero the vertex texture coordinates are
        // multiplied through the texture matrix (identity when unset).
        let dither = render_state(26) != 0;
        let tex_matrix = if tss_op(24, 0) != 0 {
            device.transforms.get(&16).copied()
        } else {
            None
        };
        // D3DTSS_ADDRESSU/V = 13/14, D3DTADDRESS_WRAP(1) by default.
        let addr_u = tss(13);
        let addr_v = tss(14);
        // The world transform lives in the canonical D3DTS_WORLDMATRIX(0)
        // slot — transform_slot() aliases the D3D6-era state 1 MM2 uses
        // onto 256 at the SetTransform/GetTransform boundary. VIEW = 2
        // and PROJECTION = 3 complete clip = v * (W * V * P); missing
        // states stay identity.
        let mut mvp = [0.0f32; 16];
        for i in 0..4 {
            mvp[i * 4 + i] = 1.0;
        }
        for state in [256u32, 2, 3] {
            if let Some(m) = device.transforms.get(&state) {
                mvp = mat_mul(mvp, *m);
            }
        }
        // D3DRS_LIGHTING (137): the game toggles it per pass around the
        // normal-carrying vehicle draws (FVF 0x112). Lighting only
        // applies to vertices with normals; normal-less vertices keep
        // their vertex colors under it.
        let lighting = if render_state(137) != 0 && dwVertexTypeDesc & 0x010 != 0 {
            Some(build_lighting(
                device,
                render_state(139),
                render_state(142) != 0,
            ))
        } else {
            None
        };
        let flip_y = !ENV_KNOBS.no_yflip;
        let vp = device
            .viewport
            .map(|v| {
                (
                    v.dwX as f32,
                    v.dwY as f32,
                    v.dwWidth as f32,
                    v.dwHeight as f32,
                    v.dvMinZ,
                    v.dvMaxZ,
                    flip_y,
                )
            })
            .unwrap_or((0.0, 0.0, rt_w as f32, rt_h as f32, 0.0, 1.0, flip_y));

        // Lock the render target now so its pixel address is known.
        drop(rt);
        let rt_addr = rt_surf.borrow_mut().lock(&mut ctx.memory).unwrap_or(0);
        // The z-buffer keeps its own dimensions: its row pitch is the
        // attached surface's width, not the render target's. The depth
        // field mask comes from the surface's declared DDPF_ZBUFFER pixel
        // format (dwZBitMask shares the dwGBitMask union member).
        let (zbuf_addr, zbuf_width, zbuf_height, zbuf_bpp, zbuf_mask) = zbuf_surf
            .and_then(|z| {
                let mut zb = z.borrow_mut();
                let mask = if zb.pixel_format.dwFlags & 0x400 != 0 {
                    zb.pixel_format.dwGBitMask
                } else {
                    0
                };
                let dims = (zb.width, zb.height, zb.bytes_per_pixel, mask);
                zb.lock(&mut ctx.memory)
                    .map(|addr| (addr, dims.0, dims.1, dims.2, dims.3))
            })
            .unwrap_or((0, 0, 0, 0, 0));

        let built = RastTargets {
            rt_surface: rt_surface_key,
            rt_addr,
            rt_width: rt_w,
            rt_height: rt_h,
            rt_bpp,
            tex_addr,
            tex_width: tex_w,
            tex_height: tex_h,
            tex_bpp,
            tex_fmt,
            mag_filter,
            min_filter,
            tex_mips,
            zbuf_addr,
            zbuf_width,
            zbuf_height,
            zbuf_bpp,
            zbuf_mask,
            cull,
            zenable,
            zwrite,
            zfunc,
            alpha_blend,
            src_blend,
            dst_blend,
            alpha_test,
            alpha_func,
            alpha_ref,
            flat_shade,
            fog_rgb: (
                ((fog_color >> 16) & 0xff) as u8,
                ((fog_color >> 8) & 0xff) as u8,
                (fog_color & 0xff) as u8,
            ),
            fog_start,
            fog_end,
            fog_linear,
            color_op,
            color_arg1,
            color_arg2,
            alpha_op,
            alpha_arg1,
            alpha_arg2,
            tex_mod_diff,
            uses_specular,
            tfactor,
            dither,
            tex_matrix,
            addr_u,
            addr_v,
            mvp,
            vp,
            lighting,
        };
        if device.targets_cache.len() >= 16 {
            device.targets_cache.clear();
        }
        let built = Arc::new(built);
        device
            .targets_cache
            .insert(cache_key, (epoch, built.clone()));
        break 'targets built;
    };

    if t.rt_bpp != 2 || (t.tex_addr != 0 && t.tex_bpp != 2) {
        log::debug!(
            "rasterize: skip prim={} verts={} rt_bpp={} tex_bpp={} tex={:#x}",
            dptPrimitiveType,
            dwVertexCount,
            t.rt_bpp,
            t.tex_bpp,
            t.tex_addr
        );
        return;
    }
    let min_verts = if dptPrimitiveType >= 4 { 3 } else { 2 };
    if t.rt_addr == 0 || dwVertexCount < min_verts {
        log::debug!(
            "rasterize: skip prim={} verts={} rt_addr={:#x}",
            dptPrimitiveType,
            dwVertexCount,
            t.rt_addr
        );
        return;
    }

    let vsize = vertex_size(dwVertexTypeDesc);
    let stride = t.rt_width * t.rt_bpp;
    // Z-testing is only meaningful when a z-buffer is actually attached and
    // its element width is one the depth path can address.
    let zbuf_addr = if t.zenable != 0 && (1..=4).contains(&t.zbuf_bpp) && !ENV_KNOBS.no_ztest {
        t.zbuf_addr
    } else {
        0
    };
    // A z-buffer with no declared z mask is treated as full-width depth.
    let zbuf_mask = if t.zbuf_mask != 0 {
        t.zbuf_mask
    } else {
        u32::MAX >> ((4 - t.zbuf_bpp.min(4)) * 8)
    };
    let zstride = t.zbuf_width * t.zbuf_bpp;

    // Expand the draw into an index stream (or implicit vertex ordinals),
    // then decompose it into independent triangles per D3DPRIMITIVETYPE.
    // The index buffer is a raw guest pointer: skip the draw when its range
    // falls outside emulated memory rather than panicking the host.
    // The scratch buffers are reused across draws — taken out of the
    // thread-local for the build and returned before the DrawCmd is
    // made; the rare skip-path returns just lose the buffers.
    // The index stream expands at call time: it reads guest memory, and
    // it bounds the vertex snapshot by the largest index actually used.
    // Both scratch buffers come from the retired-PendingDraw pool and are
    // returned by expand_draw, so a steady-state draw allocates nothing.
    let (mut verts, mut verts_raw) = PD_STASH.with(|s| {
        let mut s = s.borrow_mut();
        if s.is_empty() {
            let mut g = PD_VECS.lock().unwrap_or_else(|e| e.into_inner());
            let lo = g.len() - g.len().min(9);
            s.extend(g.drain(lo..));
        }
        s.pop().unwrap_or_default()
    });
    verts.clear();
    verts_raw.clear();
    if lpwIndices != 0 && dwIndexCount >= 2 {
        let Some(index_bytes) = dwIndexCount.checked_mul(2) else {
            return;
        };
        if !crate::ddraw::ddraw::guest_range(ctx, lpwIndices, index_bytes) {
            log::debug!(
                "rasterize: skip prim={dptPrimitiveType} - index buffer {lpwIndices:#x}+{index_bytes:#x} out of range"
            );
            return;
        }
        // guest_range proved the whole stream in-bounds — slice it once
        // rather than paying a checked Memory::read per index.
        let s = lpwIndices as usize;
        let raw = &ctx.memory.bytes[s..s + index_bytes as usize];
        verts.extend(
            raw.chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]) as u32),
        );
    } else {
        // The implicit index stream runs to dwVertexCount, so validate the
        // vertex range before materializing it; an unchecked count would
        // otherwise force a proportional host-side Vec allocation.
        let Ok(vert_bytes) = u32::try_from(dwVertexCount as u64 * u64::from(vsize)) else {
            return;
        };
        if vert_bytes != 0 && !crate::ddraw::ddraw::guest_range(ctx, lpvVertices, vert_bytes) {
            log::debug!(
                "rasterize: skip prim={dptPrimitiveType} - vertex buffer {lpvVertices:#x}+{vert_bytes:#x} out of range"
            );
            return;
        }
        verts.extend(0..dwVertexCount);
    }
    // Vertex fetches are driven by the index stream, so bound the checked
    // range by the largest index actually used rather than the declared
    // vertex count; a null or out-of-range lpvVertices skips the draw.
    let count = verts.iter().max().map_or(0, |m| *m + 1);
    let vert_bytes = count as u64 * vsize as u64;
    let Ok(vert_bytes) = u32::try_from(vert_bytes) else {
        return;
    };
    if vert_bytes != 0 && !crate::ddraw::ddraw::guest_range(ctx, lpvVertices, vert_bytes) {
        log::debug!(
            "rasterize: skip prim={dptPrimitiveType} - vertex buffer {lpvVertices:#x}+{vert_bytes:#x} out of range"
        );
        return;
    }
    let untransformed = dwVertexTypeDesc != 0x1c4;
    if untransformed {
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            log::debug!(
                "rasterize: xform fvf={:#x} mvp={:?} vp={:?}",
                dwVertexTypeDesc,
                t.mvp,
                t.vp
            );
        }
    }
    // The referenced vertex bytes are snapshotted at call time — the
    // guest may overwrite its buffers as soon as this call returns, and
    // the producer-side expansion must see the call-time values.
    let raw = ctx
        .memory
        .bytes
        .get(lpvVertices as usize..lpvVertices as usize + vert_bytes as usize)
        .unwrap_or(&[]);
    verts_raw.extend_from_slice(raw);
    let pd = PendingDraw {
        prim: dptPrimitiveType,
        fvf: dwVertexTypeDesc,
        vcount: dwVertexCount,
        vsize,
        verts_idx: verts,
        verts_raw,
        count,
        t,
        zbuf_addr,
        zbuf_mask,
        zstride,
        stride,
    };
    // A submitted draw counts for the mid-scene Clear heuristic at call
    // time: the flag lives on the emulation thread, so a `Clear` arriving
    // while this draw is still expanding on the producer already sees it.
    if !pd.verts_idx.is_empty()
        && let Some(device) = d3d_state().devices.borrow_mut().get_mut(&this)
    {
        device.drew = true;
    }
    if ENV_KNOBS.par_threads <= 1 {
        let cmd = expand_draw(pd);
        render_band(&cmd, PixMem::new(ctx.memory.bytes), -1);
        finish_draw(&cmd);
        return;
    }
    if ENV_KNOBS.no_producer {
        submit_draw(&mut ctx.memory, expand_draw(pd));
        return;
    }
    // Backpressure: a pipeline that falls far behind would let the
    // pending backlog grow without bound — wait for it to catch up.
    wait_backpressure();
    dispatch_job(&ctx.memory, ProdJob::Draw(Box::new(pd)));
}

/// Bound the producer's lead over the submitter: once the pending
/// backlog reaches `PENDING_CAP`, wait until it drains below the cap
/// before submitting more. Rather than pure-yielding, steal an
/// unexpanded job and expand it here: `expand_draw` reads only the job's
/// snapshot, the READY post mirrors the expander pool's, and the
/// submitter drains in seq order — so finishing the oldest queued job
/// shortens this wait directly. When the expand ring is empty the
/// remaining
/// gap is submitter work only the producer can do, so fall back to
/// yielding. This must not run on the producer thread (its own in-flight
/// job is part of the count) or before the pipeline exists.
fn wait_backpressure() {
    if PEND_SEQ
        .load(Ordering::Relaxed)
        .saturating_sub(PEND_DONE.load(Ordering::Acquire))
        < PENDING_CAP
    {
        return;
    }
    if IS_PRODUCER.with(|c| c.get()) || PIPELINE.get().is_none() {
        return;
    }
    let target = PEND_SEQ.load(Ordering::Relaxed) - (PENDING_CAP - 1);
    while PEND_DONE.load(Ordering::Acquire) < target {
        if ENV_KNOBS.no_steal {
            std::thread::yield_now();
            continue;
        }
        // Help the pipeline instead of yielding: expanding an oldest
        // queued job here shortens this wait directly (the submitter
        // drains READY in seq order), and once the expand ring is empty the
        // tail is raster drain — claim a free residue class and render
        // it, the same contract `drain_queued`'s MAIN_OWNER claimant uses.
        if !steal_expand_batch() && !steal_raster_class() {
            std::thread::yield_now();
        }
    }
}

/// Steal a small batch of unexpanded jobs and post them ready: claims
/// up to 8 ordinals off the ring, expands each, and posts to READY.
/// Returns false when nothing was queued.
fn steal_expand_batch() -> bool {
    let mut did = false;
    for _ in 0..8 {
        let Some(job) = expand_claim() else { break };
        expand_and_post(job.seq, job.pd);
        did = true;
    }
    did
}

/// A draw whose call-time inputs are fully snapshotted — the device
/// state lives in `t`, the geometry in `verts_idx`/`verts_raw` — but
/// whose expansion (vertex fetch, clip, per-tri setup) runs on the
/// producer thread so the raster queue stays fed while the emulation
/// thread keeps executing the guest.
struct PendingDraw {
    prim: u32,
    fvf: u32,
    vcount: u32,
    vsize: u32,
    /// Expanded index stream (implicit `0..vcount` when unindexed).
    verts_idx: Vec<u32>,
    /// Raw bytes of vertices `0..count`, snapshotted from guest memory.
    verts_raw: Vec<u8>,
    /// Highest referenced vertex index + 1 — bounds `verts_raw`.
    count: u32,
    /// Arc-shared with the device snapshot cache: a cache hit moves one
    /// pointer through the channel instead of a ~1.4 KB clone.
    t: Arc<RastTargets>,
    zbuf_addr: u32,
    zbuf_mask: u32,
    zstride: u32,
    stride: u32,
}

/// The producer end of the deferred-submit pipeline.
/// What the emulation thread can dispatch, in submission order.
enum ProdJob {
    /// Expand a snapshotted draw and submit it — expansion runs on a
    /// pool thread; hazard check, pending merge, and the queue append
    /// run on the submitter once every earlier seq has submitted.
    Draw(Box<PendingDraw>),
    /// A non-draw command (a deferred Clear fill or surface blit). The
    /// write and read spans were computed on the emulation thread; the
    /// hazard check runs on the submitter so it sees the spans of every
    /// draw submitted before this one.
    Cmd(Box<DrawCmd>, CmdSpans),
    /// Close the held-back pending draw so the caller can observe a
    /// fully-submitted queue. Counted like any other job.
    Barrier,
}

/// (write spans, read spans) for a queued command — registered with the
/// raster hazard lists at push time. A read span carries `unordered`: true when the
/// reader's row partition isn't class-aligned with writers of that
/// surface — draw texture reads always are (a pixel in class s samples
/// arbitrary texel rows), and a Copy job is unordered when its
/// `dst_row0 - src_row0` isn't a multiple of PLAN_MOD. An aligned copy
/// reads src row q in the same class a writer wrote it in, so class
/// order already places the read after every queued write and before
/// every later one — it needs no hazard flush in either direction.
type CmdSpans = (Vec<std::ops::Range<u32>>, Vec<(std::ops::Range<u32>, bool)>);

/// A job whose expansion is finished (or never needed any) waiting for
/// its turn in submission order on the submitter thread.
enum ReadyJob {
    /// `expand_draw` output — goes through `submit_draw`'s merge.
    Draw(DrawCmd),
    /// A Clear fill or deferred blit — goes through `submit_fill`.
    Fill(DrawCmd, CmdSpans),
    /// `close_pending` on the submitter.
    Barrier,
}

/// Ordered completion feed shared by the expander pool and the
/// dispatcher. `READY_RING[seq % READY_CAP]` holds the job whose seq has
/// been posted but not yet submitted; the submitter consumes strictly in
/// seq order, so pending merges and hazard checks see the same order the
/// emulation thread dispatched. The seq window in flight is bounded by
/// `PENDING_CAP` + `SUBMIT_BURST_CAP` — far below `READY_CAP` — so a
/// slot's previous occupant is always consumed before the seq wraps back
/// to it. Posters pay one atomic store; the mutex is only the condvar's
/// lost-wakeup pairing, taken on the signal path when a waiter exists.
struct ReadySlot {
    job: AtomicPtr<ReadyJob>,
}

static READY_RING: LazyLock<Box<[ReadySlot]>> = LazyLock::new(|| {
    (0..READY_CAP)
        .map(|_| ReadySlot {
            job: AtomicPtr::new(std::ptr::null_mut()),
        })
        .collect()
});
const READY_CAP: usize = 4096;

static READY: Mutex<()> = Mutex::new(());
static READY_CV: Condvar = Condvar::new();
/// Submitter waiters on `READY_CV` — incremented under `READY` before
/// `wait` so a poster that saw the lock released knows a signal is
/// needed. Gates the notify: dispatching into an awake pipeline pays
/// no futex syscall (the wait-side ordering mirrors `parked_n`).
static READY_WAITING: AtomicU32 = AtomicU32::new(0);

/// Post a finished job into the ring at its dispatch seq. Lock-free —
/// the slot is owned by this seq per the `PENDING_CAP` window, and the
/// `Release` store publishes the job contents to the submitter's
/// `Acquire` load.
fn ready_post(seq: u64, job: ReadyJob) {
    let slot = &READY_RING[(seq % READY_CAP as u64) as usize];
    slot.job
        .store(Box::into_raw(Box::new(job)), Ordering::Release);
    // The Release slot store can still sit in the store buffer while a
    // later relaxed `READY_WAITING` load completes — a waiter that
    // rechecked the slot before the store went global then sleeps
    // forever with its job posted (observed: READY slot filled,
    // submitter parked, producer spinning in `producer_barrier`). The
    // SeqCst fence orders the store before the waiter-count check —
    // the classic Dekker flag+signal pair needs both directions.
    std::sync::atomic::fence(Ordering::SeqCst);
    if READY_WAITING.load(Ordering::Relaxed) != 0 {
        // The lock orders the signal after the waiter's sleep — the
        // waiter re-checks the slot under the same lock.
        let _g = READY.lock().unwrap_or_else(|e| e.into_inner());
        READY_CV.notify_one();
    }
}

/// Recycled `(verts_idx, verts_raw)` buffers from retired PendingDraws.
/// The emulation thread pops a pair per draw and the expander returns it
/// once expansion is done, so a steady-state draw does no heap traffic for
/// its snapshot. Bounded — retired pairs past the cap just drop.
static PD_VECS: Mutex<Vec<(Vec<u32>, Vec<u8>)>> = Mutex::new(Vec::new());

thread_local! {
    /// Emulation-side stash of recycled `(verts_idx, verts_raw)` pairs,
    /// bulk-refilled under one PD_VECS lock — the expander pool returns
    /// pairs from other threads, so a per-draw lock on the shared pool
    /// contended (~3% of the emulation thread in profile).
    static PD_STASH: std::cell::RefCell<Vec<(Vec<u32>, Vec<u8>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Snapshot draws awaiting expansion, in a lock-free ring like
/// `READY_RING`. Single producer — only the emulation thread pushes
/// (`steal_expand_batch` claims, it never posts). Expanders claim the
/// head ordinal by CAS and take that slot; the in-flight draw window is
/// bounded by `PENDING_CAP`, so `EXPAND_CAP` slots can't collide. The
/// shared wait predicate is "slot[head] non-null", so `notify_one`
/// stays correct.
struct ExpandJob {
    seq: u64,
    pd: Box<PendingDraw>,
}

static EXPAND_RING: LazyLock<Box<[AtomicPtr<ExpandJob>]>> = LazyLock::new(|| {
    (0..EXPAND_CAP)
        .map(|_| AtomicPtr::new(std::ptr::null_mut()))
        .collect()
});
const EXPAND_CAP: usize = 4096;
/// Next unclaimed draw ordinal — consumers CAS it upward one at a time.
static EXPAND_HEAD: AtomicU64 = AtomicU64::new(0);
/// Next draw ordinal to post — written by the single producer thread.
static EXPAND_TAIL: AtomicU64 = AtomicU64::new(0);
static EXPAND_LOCK: Mutex<()> = Mutex::new(());
static EXPAND_CV: Condvar = Condvar::new();
/// Expander waiters on `EXPAND_CV` — same no-lost-wakeup contract as
/// `READY_WAITING`: set under `EXPAND_LOCK` before `wait`.
static EXPAND_WAITING: AtomicU32 = AtomicU32::new(0);

/// Claim and take the head draw ordinal, or `None` while none is
/// posted. The CAS is the claim; a loser retries with the new head.
fn expand_claim() -> Option<Box<ExpandJob>> {
    loop {
        let i = EXPAND_HEAD.load(Ordering::Acquire);
        let slot = &EXPAND_RING[(i % EXPAND_CAP as u64) as usize];
        if slot.load(Ordering::Acquire).is_null() {
            return None;
        }
        if EXPAND_HEAD
            .compare_exchange(i, i + 1, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            continue;
        }
        // Only the winner of ordinal `i` writes this slot back to null;
        // the pointer can't be stale — posting seq windows never wrap.
        let p = slot.swap(std::ptr::null_mut(), Ordering::Acquire);
        return Some(unsafe { Box::from_raw(p) });
    }
}
/// Spin iterations a consumer runs before parking — during a draw
/// burst the queue refills in microseconds, so a short atomic-read
/// spin replaces most sleep+signal cycles. Past the budget (menus,
/// loads) the thread parks on the condvar as before.
const QUEUE_SPIN: u32 = 4096;

/// Jobs dispatched / jobs fully submitted. The pair counts in-flight
/// work for `producer_barrier` and backpressure.
static PEND_SEQ: AtomicU64 = AtomicU64::new(0);
static PEND_DONE: AtomicU64 = AtomicU64::new(0);
/// THESEUS_FLUSH_STATS: submitter thread busy-ns per stats window.
static PROD_BUSY_NS: AtomicU64 = AtomicU64::new(0);
/// Whether a pending draw is held back on the submitter — lets
/// `producer_barrier` skip the round-trip when nothing is pending.
/// Written after the submit-side PENDING_DRAW mutation, before the
/// submitter reports the job done.
static PENDING_ACTIVE: AtomicBool = AtomicBool::new(false);
static PIPELINE: OnceLock<()> = OnceLock::new();

thread_local! {
    /// Set on the submitter thread so a submit-side `flush_raster`
    /// (hazard flush, queue overflow) doesn't wait on itself.
    static IS_PRODUCER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Serializes queue appends and span-list registration against the
/// `flush_raster` reclaim, which resets `qlen` and clears the span
/// lists. The submitter pushes while the emulation thread reclaims, so
/// the pairing must be atomic or a push could land in a just-collected
/// slot (lost draw) or lose its just-registered spans (missed hazard).
static SUBMIT_LOCK: Mutex<()> = Mutex::new(());

/// Deep-enough pending backlog to absorb a draw burst; past it the
/// emulation thread waits for expansion rather than letting the queue
/// grow without bound. MM2 submits draws in bursts of a few hundred.
const PENDING_CAP: u64 = 1024;
/// Max jobs the submitter drains from `READY` before processing them.
/// Without a bound, a producer that outpaces the submitter keeps `next`
/// present forever and the drain loop accumulates the whole backlog in
/// `burst` without ever running the submit/`PEND_DONE` step.
const SUBMIT_BURST_CAP: usize = 512;

/// Spawn the expander pool and the submitter once. Expanders turn
/// snapshotted `PendingDraw`s into `DrawCmd`s concurrently — each draw
/// is fully snapshotted, so expansion order is irrelevant — while the
/// submitter applies the results in dispatch order, which is the only
/// part of the pipeline the raster queue's ordering rules care about.
fn pipeline(mem_bytes: usize, mem_len: usize) {
    PIPELINE.get_or_init(|| {
        let n = (ENV_KNOBS.par_threads / 4).clamp(1, 3);
        for i in 0..n {
            std::thread::Builder::new()
                .name(format!("rast-expand{i}"))
                .spawn(|| {
                    loop {
                        // Spin on the head slot first — a burst refill
                        // lands in microseconds, and the spin never
                        // touches the mutex the producer's signal needs.
                        let mut job = None;
                        let mut spins = 0u32;
                        loop {
                            if let Some(j) = expand_claim() {
                                job = Some(j);
                                break;
                            }
                            if spins < QUEUE_SPIN {
                                spins += 1;
                                std::hint::spin_loop();
                                continue;
                            }
                            // Park via the pairing lock: the producer
                            // signals under it, so its slot store is
                            // ordered before this re-check.
                            let mut g = EXPAND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                            EXPAND_WAITING.fetch_add(1, Ordering::Relaxed);
                            while job.is_none() {
                                if let Some(j) = expand_claim() {
                                    job = Some(j);
                                    break;
                                }
                                g = EXPAND_CV.wait(g).unwrap_or_else(|e| e.into_inner());
                            }
                            EXPAND_WAITING.fetch_sub(1, Ordering::Relaxed);
                            break;
                        }
                        let job = job.unwrap();
                        expand_and_post(job.seq, job.pd);
                    }
                })
                .expect("raster expander spawn");
        }
        std::thread::Builder::new()
            .name("rast-submit".into())
            .spawn(move || {
                IS_PRODUCER.with(|c| c.set(true));
                // A `Memory` view over the static guest image — the same
                // aliasing the raster workers already use via PixMem.
                let mut mem = Memory::from_bytes_slice(unsafe {
                    std::slice::from_raw_parts_mut(mem_bytes as *mut u8, mem_len)
                });
                let mut burst: Vec<ReadyJob> = Vec::new();
                let mut next = 0u64;
                loop {
                    loop {
                        // A flood can keep `next` present forever — the
                        // ring always holds the next seq while the
                        // producer outpaces the submitter. Cap the burst
                        // so `PEND_DONE` bumps run periodically; an
                        // unbounded burst otherwise stalls
                        // `producer_barrier` waiters (they only observe
                        // `PEND_DONE`, not `next`).
                        if burst.len() >= SUBMIT_BURST_CAP {
                            break;
                        }
                        let slot = &READY_RING[(next % READY_CAP as u64) as usize];
                        let mut p = slot.job.load(Ordering::Acquire);
                        if p.is_null() {
                            if !burst.is_empty() {
                                break;
                            }
                            // Spin on the slot itself — a burst refill
                            // lands in microseconds, no lock at all.
                            let mut spins = 0u32;
                            while p.is_null() && spins < QUEUE_SPIN {
                                spins += 1;
                                std::hint::spin_loop();
                                p = slot.job.load(Ordering::Acquire);
                            }
                            while p.is_null() {
                                // Park via the pairing lock: the poster
                                // signals under it, so its store is
                                // ordered before this re-check.
                                let mut g = READY.lock().unwrap_or_else(|e| e.into_inner());
                                READY_WAITING.fetch_add(1, Ordering::Relaxed);
                                p = slot.job.load(Ordering::Acquire);
                                while p.is_null() {
                                    g = READY_CV.wait(g).unwrap_or_else(|e| e.into_inner());
                                    p = slot.job.load(Ordering::Acquire);
                                }
                                READY_WAITING.fetch_sub(1, Ordering::Relaxed);
                            }
                        }
                        slot.job.store(std::ptr::null_mut(), Ordering::Relaxed);
                        // SAFETY: the slot was posted with
                        // `Box::into_raw` and is consumed exactly once —
                        // the seq window can't wrap before the consume.
                        burst.push(*unsafe { Box::from_raw(p) });
                        next += 1;
                    }
                    let n = burst.len() as u64;
                    for job in burst.drain(..) {
                        // Two clock reads per job are pure overhead when the
                        // knob is off — `PROD_BUSY_NS` is only read under it.
                        let t0 = ENV_KNOBS.flush_prof.then(std::time::Instant::now);
                        let r =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match job {
                                ReadyJob::Draw(cmd) => submit_draw(&mut mem, cmd),
                                ReadyJob::Fill(cmd, spans) => submit_fill(&mut mem, cmd, spans),
                                ReadyJob::Barrier => close_pending(&mut mem),
                            }));
                        if r.is_err() {
                            log::error!("raster submitter: job panicked");
                        }
                        if let Some(t0) = t0 {
                            PROD_BUSY_NS
                                .fetch_add(t0.elapsed().as_nanos() as u64, Ordering::Relaxed);
                        }
                    }
                    // Posted (or dropped on panic) — either way the jobs are
                    // no longer in flight. One bump per burst: waiters only
                    // observe the total.
                    PEND_DONE.fetch_add(n, Ordering::Release);
                }
            })
            .expect("raster submitter spawn");
    });
}

/// Expand one pending draw, converting a panic into a placeholder —
/// a dropped draw's seq must still reach the submitter or the
/// seq-ordered drain wedges forever; Barrier is the no-op placeholder.
fn expand_pd(pd: Box<PendingDraw>) -> ReadyJob {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| expand_draw(*pd))) {
        Ok(c) => ReadyJob::Draw(c),
        Err(_) => {
            log::error!("raster expander: draw panicked");
            ReadyJob::Barrier
        }
    }
}

/// Expand one pending draw and post it into the READY reorder map —
/// shared by the expander pool and the emulation thread's backpressure
/// steal. Per-job posting keeps seq gaps tight: the submitter blocks on
/// the smallest missing seq, so batching inserts would stall it for a
/// whole batch's expansion time.
fn expand_and_post(seq: u64, pd: Box<PendingDraw>) {
    // Expand BEFORE taking READY — expansion can lock PD_VECS and run long,
    // and holding READY across it starves the submitter for the whole batch.
    let job = expand_pd(pd);
    ready_post(seq, job);
}

/// Dispatch a job into the pipeline in submission order. The seq is
/// claimed here so the reorder map can restore order over
/// out-of-order expander completions.
fn dispatch_job(mem: &Memory, job: ProdJob) -> u64 {
    pipeline(mem.bytes.as_ptr() as usize, mem.bytes.len());
    let seq = PEND_SEQ.fetch_add(1, Ordering::Release);
    match job {
        ProdJob::Draw(pd) => {
            let e = EXPAND_TAIL.fetch_add(1, Ordering::Relaxed);
            EXPAND_RING[(e % EXPAND_CAP as u64) as usize].store(
                Box::into_raw(Box::new(ExpandJob { seq, pd })),
                Ordering::Release,
            );
            // See `ready_post`: the Release store can still be buffered
            // while a later relaxed `EXPAND_WAITING` load completes —
            // the SeqCst fence closes the lost-wakeup window.
            std::sync::atomic::fence(Ordering::SeqCst);
            if EXPAND_WAITING.load(Ordering::Relaxed) != 0 {
                let _g = EXPAND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                EXPAND_CV.notify_one();
            }
        }
        ProdJob::Cmd(cmd, spans) => {
            ready_post(seq, ReadyJob::Fill(*cmd, spans));
        }
        ProdJob::Barrier => {
            ready_post(seq, ReadyJob::Barrier);
        }
    }
    seq
}

/// Wait until every job dispatched so far has been fully submitted —
/// and, if a pending draw is held back, send a Barrier job so the
/// submitter pushes it before reporting. Afterwards everything ordered
/// before this point is queued. Called ahead of anything that must
/// observe the queue — `flush_raster`, the Clear `drew` read — so a
/// still-expanding draw can't jump past the point that needs it queued.
fn producer_barrier(mem: &Memory) {
    if IS_PRODUCER.with(|c| c.get()) {
        return;
    }
    if PIPELINE.get().is_none() {
        return;
    }
    // First wait only covers expansion: pre-barrier jobs are all
    // submitted, so PENDING_ACTIVE is settled — a draw that becomes
    // pending later belongs to a post-barrier job and stays held.
    let seq = PEND_SEQ.load(Ordering::Acquire);
    while PEND_DONE.load(Ordering::Acquire) < seq {
        if ENV_KNOBS.no_steal || (!steal_expand_batch() && !steal_raster_class()) {
            std::thread::yield_now();
        }
    }
    if !PENDING_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let bseq = dispatch_job(mem, ProdJob::Barrier);
    while PEND_DONE.load(Ordering::Acquire) < bseq + 1 {
        if ENV_KNOBS.no_steal || (!steal_expand_batch() && !steal_raster_class()) {
            std::thread::yield_now();
        }
    }
}

/// Expand a snapshotted draw into a queueable command: decompose the
/// primitive into triangles/segments, materialize each referenced
/// vertex, clip in clip space, and run the per-tri setup. Reads only
/// `pd`'s snapshot — never live guest memory — so it can run on the
/// producer thread.
fn expand_draw(pd: PendingDraw) -> DrawCmd {
    let t = &pd.t;
    let mut sc = DRAW_SCRATCH.with(|s| std::mem::take(&mut *s.borrow_mut()));
    let triangles = &mut sc.tris;
    let segments = &mut sc.segs;
    triangles.clear();
    segments.clear();
    let verts = &pd.verts_idx;
    match pd.prim {
        // D3DPT_LINELIST: consecutive vertex pairs are independent segments.
        2 => {
            for seg in verts.chunks_exact(2) {
                segments.push([seg[0], seg[1]]);
            }
        }
        // D3DPT_LINESTRIP: consecutive vertices form a connected chain.
        3 => {
            for seg in verts.windows(2) {
                segments.push([seg[0], seg[1]]);
            }
        }
        // D3DPT_TRIANGLELIST: each consecutive triple is one triangle.
        4 => {
            for tri in verts.chunks_exact(3) {
                triangles.push([tri[0], tri[1], tri[2]]);
            }
        }
        // D3DPT_TRIANGLESTRIP: alternating winding so every emitted
        // triangle has the same orientation.
        5 => {
            for i in 2..verts.len() {
                if i % 2 == 0 {
                    triangles.push([verts[i - 2], verts[i - 1], verts[i]]);
                } else {
                    triangles.push([verts[i - 1], verts[i - 2], verts[i]]);
                }
            }
        }
        // D3DPT_TRIANGLEFAN: every triangle shares the first vertex.
        6 => {
            for i in 2..verts.len() {
                triangles.push([verts[0], verts[i - 1], verts[i]]);
            }
        }
        _ => {}
    }

    // Materialize each primitive's vertex set. RHW geometry reads straight
    // through; untransformed geometry is clipped in clip space against the
    // near plane before projection — D3D's real clip volume — so a
    // camera-straddling primitive shrinks to its visible part instead of
    // degenerating (dropped triangles) or exploding (near-plane slivers).
    // The materialized seg buffer moves into the DrawCmd — pull a
    // recycled Vec from the pool; the flush reclaim returns it.
    // Without a texture transform, each materialized triple feeds
    // tri_setup directly and the tri_verts scratch list never fills.
    let tri_verts = &mut sc.tri_verts;
    let mut seg_verts: Vec<[RhwVertex; 2]> = SEG_VERT_POOL
        .with(|p| p.borrow_mut().pop())
        .unwrap_or_default();
    let mut tris: Vec<TriSetup> = TRI_VERT_POOL
        .with(|p| p.borrow_mut().pop())
        .unwrap_or_default();
    tri_verts.clear();
    seg_verts.clear();
    tris.clear();
    let direct = t.tex_matrix.is_none();
    let mut verts_raw = pd.verts_raw;
    let vmem = Memory::from_bytes_slice(&mut verts_raw);
    if pd.fvf != 0x1c4 {
        // FVF-derived field offsets are constant for the whole draw.
        let offs = fvf_offsets(pd.fvf);
        let noff = 12
            + if pd.fvf & 0x1000 != 0 || pd.fvf & 0x8000 != 0 {
                4
            } else {
                0
            };
        let cbuf = &mut sc.cbuf;
        cbuf.clear();
        cbuf.extend((0..pd.count).map(|i| {
            let rec = VRec::new(&vmem, i * pd.vsize, pd.vsize);
            let mut cv = read_clip_vertex(rec, pd.fvf, &t.mvp, offs);
            if let Some(lighting) = &t.lighting {
                light_vertex(rec, noff, lighting, &mut cv);
            }
            cv
        }));
        for tri in triangles.iter() {
            let poly = clip_poly_near(&[
                cbuf[tri[0] as usize],
                cbuf[tri[1] as usize],
                cbuf[tri[2] as usize],
            ]);
            for i in 2..poly.len() {
                if let (Some(a), Some(b), Some(c)) = (
                    project_clip(&poly[0], &t.vp),
                    project_clip(&poly[i - 1], &t.vp),
                    project_clip(&poly[i], &t.vp),
                ) {
                    if direct {
                        if let Some(s) = tri_setup(a, b, c, t) {
                            tris.push(s);
                        }
                    } else {
                        tri_verts.push([a, b, c]);
                    }
                }
            }
        }
        for seg in segments.iter() {
            if let Some((ca, cb)) = clip_seg_near(&cbuf[seg[0] as usize], &cbuf[seg[1] as usize])
                && let (Some(a), Some(b)) = (project_clip(&ca, &t.vp), project_clip(&cb, &t.vp))
            {
                seg_verts.push([a, b]);
            }
        }
    } else {
        let vbuf = &mut sc.vbuf;
        vbuf.clear();
        vbuf.extend((0..pd.count).map(|i| read_vertex(VRec::new(&vmem, i * pd.vsize, pd.vsize))));
        for tri in triangles.iter() {
            let (a, b, c) = (
                vbuf[tri[0] as usize],
                vbuf[tri[1] as usize],
                vbuf[tri[2] as usize],
            );
            if direct {
                if let Some(s) = tri_setup(a, b, c, t) {
                    tris.push(s);
                }
            } else {
                tri_verts.push([a, b, c]);
            }
        }
        for seg in segments.iter() {
            seg_verts.push([vbuf[seg[0] as usize], vbuf[seg[1] as usize]]);
        }
    }
    // Texture-coordinate transforms ride along with the queued vertex
    // copies — each materialized vertex is transformed exactly once, and
    // before tri_setup since the uv gradients read the transformed coords.
    if let Some(m) = &t.tex_matrix {
        for v in tri_verts
            .iter_mut()
            .flatten()
            .chain(seg_verts.iter_mut().flatten())
        {
            transform_texcoords(v, m);
        }
        // Per-tri setup runs once here, not once per claimed residue
        // class: every derived constant is a pure function of the
        // vertices and the render-target snapshot. Degenerate and culled
        // tris drop out.
        tris.extend(
            tri_verts
                .iter()
                .filter_map(|&[a, b, c]| tri_setup(a, b, c, t)),
        );
    }
    let (cmd_min_y, cmd_max_y) = row_range(&tris, &seg_verts, t.rt_height);
    // The residue-class buckets stay empty until `push_cmd`: a draw that
    // merges into the pending command would otherwise rebuild them over
    // the whole accumulated tri list on every merge.
    // The transient buffers are done — return them for the next draw.
    DRAW_SCRATCH.with(|s| *s.borrow_mut() = sc);
    // The snapshot pair is consumed — recycle it for the next rasterize
    // call so steady-state draws stop allocating. 32 pairs covers the
    // in-flight backlog without letting the pool pin whole vertex buffers.
    let mut verts_idx = pd.verts_idx;
    verts_idx.clear();
    verts_raw.clear();
    {
        let mut pool = PD_VECS.lock().unwrap_or_else(|e| e.into_inner());
        if pool.len() < 32 {
            pool.push((verts_idx, verts_raw));
        }
    }

    DrawCmd {
        prim: pd.prim,
        fvf: pd.fvf,
        vcount: pd.vcount,
        // The snapshot clone lands on the producer thread — the
        // emulation thread only cloned the Arc at call time.
        t: (*pd.t).clone(),
        zbuf_addr: pd.zbuf_addr,
        zbuf_mask: pd.zbuf_mask,
        zstride: pd.zstride,
        stride: pd.stride,
        tris,
        seg_verts,
        cls_tris: Vec::new(),
        cls_off: [0; PLAN_MOD + 1],
        fill: None,
        copy: None,
        min_y: cmd_min_y,
        max_y: cmd_max_y,
        pixels_written: AtomicU32::new(0),
        last_color: AtomicU32::new(0),
        probe_hit: AtomicBool::new(false),
        probe_miss: AtomicBool::new(false),
    }
}

/// Bound on a merged command's tri count — bounds `bucket_tris` rebuilds
/// and keeps one command from becoming a serial bottleneck per class.
const MERGE_TRI_CAP: usize = 1024;

/// Bound on a merged fill command's job count — BltFast bursts merge into
/// one queued command instead of one slot per blit, and the cap keeps a
/// single command's row walk bounded.
const MERGE_FILL_CAP: usize = 512;

/// Push the held-back draw into the queue if one is waiting. Called by
/// every surface-observation point (inside `flush_raster`) and before a
/// non-draw command so queue order stays submission order.
fn close_pending(mem: &mut Memory) {
    let p = PENDING_DRAW.with(|d| d.borrow_mut().take());
    if let Some(cmd) = p {
        // Clear ACTIVE only after the push publishes: the flush_raster
        // fast path tests qlen==0 && !PENDING_ACTIVE — clearing first
        // would open a window where a mid-push draw looks invisible.
        push_cmd(mem, cmd);
        PENDING_ACTIVE.store(false, Ordering::Release);
    }
}

/// The pixel spans a queued command touches: (written, read). Draws
/// write their render target and sample their texture; fills only
/// write. Registered at push time so the shared lists always describe
/// exactly the queued batch.
fn cmd_spans(cmd: &DrawCmd) -> CmdSpans {
    if cmd.copy.is_some() {
        // The deferred-present copy needs no span registration: its
        // ordering against both earlier and later writers of the back
        // buffer comes from per-class submission order, and registering
        // the read would force every subsequent back-buffer draw to
        // flush — defeating the deferral.
        (Vec::new(), Vec::new())
    } else if let Some(jobs) = &cmd.fill {
        (
            jobs.iter()
                .map(|j| j.addr..j.addr.saturating_add(j.rows * j.pitch))
                .collect(),
            // Copy-mode jobs (deferred blits) read a second surface —
            // registered so a later queued writer of that span flushes
            // rather than racing the read across residue classes. A copy
            // whose dst row0 shares the src's residue reads each row in
            // the same class its writers ran in — already ordered — so
            // it registers unordered=false and triggers no flush.
            jobs.iter()
                .filter_map(|j| match j.mode {
                    FillMode::Copy {
                        src,
                        src_row0,
                        src_pitch,
                        ..
                    } => Some((
                        src..src.saturating_add(j.rows * src_pitch),
                        (j.row0 ^ src_row0) & (PLAN_MOD as u32 - 1) != 0,
                    )),
                    _ => None,
                })
                .collect(),
        )
    } else {
        let rt = tex_span(cmd.t.rt_addr, cmd.t.rt_width, cmd.t.rt_height, cmd.t.rt_bpp);
        let rts = if rt.start == 0 { Vec::new() } else { vec![rt] };
        // A draw's texture reads key on UV, not the sampled surface's
        // row partition — unordered vs queued writers by definition.
        (rts, tex_spans(&cmd.t).map(|s| (s, true)).collect())
    }
}

/// True when `cmd` would race a queued command: its texture reads
/// overlap a queued write, or its render target overlaps a queued
/// texture read. A hazard means the new command must not share the
/// queue with the conflicting one — the caller flushes first.
fn queue_hazard(cmd: &DrawCmd) -> bool {
    let overlap =
        |a: &std::ops::Range<u32>, b: &std::ops::Range<u32>| a.start < b.end && b.start < a.end;
    let (w, t) = cmd_spans(cmd);
    let q_rts = d3d_state()
        .raster_rt_spans
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let q_texs = d3d_state()
        .raster_tex_spans
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // `t` flags are the command's own reads — a draw's tex reads are
    // always unordered vs queued writers, so only the span matters here.
    t.iter().any(|(s, _)| q_rts.iter().any(|r| overlap(s, r)))
        || w.iter()
            .any(|s| q_texs.iter().any(|(r, unord)| *unord && overlap(s, r)))
}

/// Route a finished draw into the queue: identical-state draws merge
/// into the held-back pending slot; anything else pushes the pending
/// draw first (registering its spans) so the hazard check sees every
/// earlier-submitted command. Runs on the producer thread under the
/// producer pipeline, or on the emulation thread when it is off.
fn submit_draw(mem: &mut Memory, mut cmd: DrawCmd) {
    debug_assert!(cmd.fill.is_none());
    // The pending slot is taken out (not borrowed) while pushing so a
    // queue-cap flush inside push_cmd can reenter close_pending.
    let mut p_opt = PENDING_DRAW.with(|d| d.borrow_mut().take());
    if let Some(p) = p_opt.as_mut()
        && p.fill.is_none()
        && p.tris.len() + cmd.tris.len() <= MERGE_TRI_CAP
        && p.t == cmd.t
        && p.zbuf_addr == cmd.zbuf_addr
        && p.stride == cmd.stride
        && p.zstride == cmd.zstride
        && p.zbuf_mask == cmd.zbuf_mask
    {
        // Merged draws share `t`, so they share spans — the merged
        // command's hazard picture is unchanged.
        p.vcount += cmd.vcount;
        p.min_y = p.min_y.min(cmd.min_y);
        p.max_y = p.max_y.max(cmd.max_y);
        p.tris.append(&mut cmd.tris);
        p.seg_verts.append(&mut cmd.seg_verts);
        // Hand the drained buffers back to the pools.
        recycle_verts(&mut cmd);
        PENDING_DRAW.with(|d| *d.borrow_mut() = p_opt);
        return;
    }
    if let Some(p) = p_opt.take() {
        push_cmd(mem, p);
    }
    if queue_hazard(&cmd) {
        flush_raster(mem);
    }
    PENDING_ACTIVE.store(true, Ordering::Relaxed);
    PENDING_DRAW.with(|d| *d.borrow_mut() = Some(cmd));
}

/// Route a deferred Clear fill or surface blit into the queue: the
/// pending draw lands first (it was submitted earlier), then the job's
/// write spans check against queued texture reads and its read spans
/// against queued writes — a conflict flushes so the job can't overwrite
/// pixels a queued draw still samples or read pixels a queued draw is
/// still due to write (a deferred blit's source reads are not
/// class-aligned with another command's writes to them).
fn submit_fill(mem: &mut Memory, mut cmd: DrawCmd, spans: CmdSpans) {
    let (w_spans, r_spans) = &spans;
    if ENV_KNOBS.flush_stats {
        FILL_CALLS.fetch_add(1, Ordering::Relaxed);
    }
    debug_assert!(cmd.fill.is_some() || cmd.copy.is_some());
    // A held-back non-fill command pushes first so its spans register
    // ahead of the hazard check — the check must see every command that
    // precedes this one. A pending FILL stays back: fills merge below.
    let mut p_opt = PENDING_DRAW.with(|d| d.borrow_mut().take());
    if !p_opt.as_ref().is_some_and(|p| p.fill.is_some())
        && let Some(p) = p_opt.take()
    {
        push_cmd(mem, p);
        // The held-back slot is empty now — clear the flag before the
        // hazard flush below, whose exit check spins on a stale
        // `PENDING_ACTIVE` when nothing is actually pending.
        PENDING_ACTIVE.store(false, Ordering::Release);
    }
    let overlap =
        |a: &std::ops::Range<u32>, b: &std::ops::Range<u32>| a.start < b.end && b.start < a.end;
    let hazard = {
        let st = d3d_state();
        let q_rts = st.raster_rt_spans.lock().unwrap_or_else(|e| e.into_inner());
        let q_texs = st
            .raster_tex_spans
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // `w`: our writes vs queued UNORDERED reads — a class-aligned
        // copy's read of our dst already ran in that row's class ahead
        // of our write. `r`: our reads vs queued writes — each read span
        // carries its own unordered flag (misaligned copies only).
        let w = w_spans
            .iter()
            .any(|s| q_texs.iter().any(|(t, unord)| *unord && overlap(s, t)));
        let r = r_spans
            .iter()
            .any(|(s, unord)| *unord && q_rts.iter().any(|t| overlap(s, t)));
        if ENV_KNOBS.flush_stats {
            if w {
                FILL_HAZ_W.fetch_add(1, Ordering::Relaxed);
            }
            if r {
                FILL_HAZ_R.fetch_add(1, Ordering::Relaxed);
            }
            if (w || r)
                && cmd
                    .fill
                    .as_ref()
                    .is_some_and(|j| j.iter().any(|j| matches!(j.mode, FillMode::Copy { .. })))
            {
                FILL_HAZ_COPY.fetch_add(1, Ordering::Relaxed);
            }
        }
        w || r
    };
    if hazard {
        if ENV_KNOBS.flush_stats {
            FILL_HAZ.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(p) = p_opt.take() {
            push_cmd(mem, p);
        }
        flush_raster(mem);
        push_cmd(mem, cmd);
        // Both jobs are queued now — nothing is held back. Clear the
        // flag after the pushes publish: a stale `PENDING_ACTIVE` would
        // stall every later flush's `!PENDING_ACTIVE` fast-path forever.
        PENDING_ACTIVE.store(false, Ordering::Release);
        return;
    }
    if let Some(cf) = cmd.fill.as_mut() {
        // Consecutive fills merge into the held-back pending fill — the
        // game's BltFast bursts would otherwise put one queue slot each
        // ahead of the frame's deferred present and stall every drain.
        // In-order job lists preserve pixel order exactly, and the
        // hazard check above cleared the merge against every earlier
        // queued command, so merging needs no queue-span re-check.
        let mut merged = false;
        if let Some(p) = p_opt.as_mut()
            && let Some(pf) = p.fill.as_mut()
        {
            // Jobs in one command run in order only within a single
            // residue class; a copy job's src rows key on its own row0,
            // so a merged blit reading rows an earlier job wrote (or
            // writing rows it reads) can race across classes. Writes to
            // the same rows are class-aligned and order fine — only the
            // cross terms must stay disjoint.
            let disjoint = PENDING_FILL_SPANS.with(|s| {
                let s = s.borrow();
                w_spans
                    .iter()
                    .all(|x| s.1.iter().all(|t| !overlap(x, &t.0)))
                    && r_spans
                        .iter()
                        .all(|x| s.0.iter().all(|t| !overlap(&x.0, t)))
            });
            if disjoint && pf.len() + cf.len() <= MERGE_FILL_CAP {
                pf.append(cf);
                PENDING_FILL_SPANS.with(|s| {
                    let mut s = s.borrow_mut();
                    for w in w_spans {
                        if !s.0.contains(w) {
                            s.0.push(w.clone());
                        }
                    }
                    for r in r_spans {
                        if !s.1.contains(r) {
                            s.1.push(r.clone());
                        }
                    }
                });
                merged = true;
            }
        }
        if merged {
            PENDING_DRAW.with(|d| *d.borrow_mut() = p_opt);
            return;
        }
        if let Some(p) = p_opt.take() {
            push_cmd(mem, p);
        }
        PENDING_FILL_SPANS.with(|s| *s.borrow_mut() = spans);
        PENDING_ACTIVE.store(true, Ordering::Relaxed);
        PENDING_DRAW.with(|d| *d.borrow_mut() = Some(cmd));
        return;
    }
    if let Some(p) = p_opt.take() {
        push_cmd(mem, p);
    }
    push_cmd(mem, cmd);
    // Copy-mode commands hold nothing back either — same stale-flag fix.
    PENDING_ACTIVE.store(false, Ordering::Release);
}

// Reclaimed `DrawCmd` boxes — the queue allocates and frees one per
// draw; reusing the box skips the allocator. Push and reclaim both run
// under SUBMIT_LOCK, so a thread-local suffices on whichever side runs.
thread_local! {
    static CMD_BOX_POOL: std::cell::RefCell<Vec<*mut DrawCmd>> = const {
        std::cell::RefCell::new(Vec::new())
    };
}

/// Append `cmd` to the deferred raster queue, registering its pixel
/// spans, and wake a worker so it streams while the guest keeps
/// executing. Span registration and the append share the SUBMIT_LOCK
/// critical section with `flush_raster`'s reclaim, so a push can never
/// lose its spans or land in a just-collected slot. THESEUS_NO_STREAM
/// leaves workers parked until a flush — the old drain-at-flush
/// batching.
fn push_cmd(mem: &mut Memory, mut cmd: DrawCmd) {
    // Bucketing is deferred to the actual enqueue so a command that
    // spent time in the pending slot pays for it exactly once.
    if cmd.fill.is_none() {
        let cls = CLS_POOL.with(|p| p.borrow_mut().pop()).unwrap_or_default();
        (cmd.cls_tris, cmd.cls_off) = bucket_tris(&cmd.tris, cls);
    }
    let pool = raster_pool();
    loop {
        if pool.qlen.load(Ordering::Relaxed) >= QUEUE_CAP {
            // Over-capacity just means an early flush — drains and resets.
            // Runs before the lock: the reclaim inside takes SUBMIT_LOCK.
            flush_raster(mem);
        }
        let _g = SUBMIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let i = pool.qlen.load(Ordering::Relaxed);
        if i >= QUEUE_CAP {
            // A concurrent pusher (producer thread + the deferred-present
            // copy on the emulation thread) filled the queue between the
            // early check and the lock — drop the lock, drain, retry.
            drop(_g);
            flush_raster(mem);
            continue;
        }
        // Register the command's pixel spans with the queue — the
        // render-to-texture overlap check walks these deduplicated lists.
        {
            let mut q_rts = d3d_state()
                .raster_rt_spans
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut q_texs = d3d_state()
                .raster_tex_spans
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let (writes, reads) = cmd_spans(&cmd);
            for s in writes {
                if !q_rts.contains(&s) {
                    q_rts.push(s);
                }
            }
            for (s, unord) in reads {
                // Same span seen twice: a later unordered reader upgrades
                // the flag — a write then must flush for it either way.
                match q_texs.iter_mut().find(|(r, _)| *r == s) {
                    Some(e) => e.1 |= unord,
                    None => q_texs.push((s, unord)),
                }
            }
        }
        let b = match CMD_BOX_POOL.with(|p| p.borrow_mut().pop()) {
            // SAFETY: pooled boxes came from `Box::into_raw` below; reuse
            // overwrites the drained contents before publishing.
            Some(p) => {
                let mut b = unsafe { Box::from_raw(p) };
                *b = cmd;
                b
            }
            None => Box::new(cmd),
        };
        pool.slots[i].store(Box::into_raw(b) as usize, Ordering::Relaxed);
        let bytes = mem.bytes.as_ptr() as usize;
        if pool.bytes.load(Ordering::Relaxed) != bytes {
            pool.bytes.store(bytes, Ordering::Relaxed);
            pool.nbytes.store(mem.bytes.len(), Ordering::Relaxed);
        }
        pool.qlen.store(i + 1, Ordering::Release);
        if !ENV_KNOBS.no_stream {
            // A notify is only needed when a worker is parked AND the push
            // made a free class claimable. The parked count is a lock-free
            // read — a 0 means nobody can be sleeping on a stale view, so
            // the lock + span scan only run when a waiter actually exists.
            // The SeqCst fence keeps the `qlen` store from trailing the
            // `parked_n` check in the store buffer — a worker whose
            // recheck ran before the store went global would otherwise
            // sleep on claimable work (same Dekker pair as `ready_post`).
            std::sync::atomic::fence(Ordering::SeqCst);
            if pool.parked_n.load(Ordering::Acquire) != 0 && pool.has_claimable() {
                let _p = pool.park.lock().unwrap_or_else(|e| e.into_inner());
                pool.go.notify_all();
            }
        }
        break;
    }
}

/// Pixel span of a surface (saturating at the 4GB edge).
fn tex_span(addr: u32, w: u32, h: u32, bpp: u32) -> std::ops::Range<u32> {
    addr..addr.saturating_add(w * h * bpp)
}

/// The base texture plus mip spans a target samples; addr==0 means unset.
fn tex_spans(t: &RastTargets) -> impl Iterator<Item = std::ops::Range<u32>> + '_ {
    std::iter::once(tex_span(t.tex_addr, t.tex_width, t.tex_height, t.tex_bpp))
        .chain(t.tex_mips.iter().map(|&(p, w, h)| tex_span(p, w, h, 2)))
        .filter(|s| s.start != 0)
}

/// Emit the per-draw diagnostics. `drew_since_clear` is latched at
/// enqueue — a Clear can arrive while this draw is still queued.
fn finish_draw(cmd: &DrawCmd) {
    if cmd.fill.is_some() || cmd.copy.is_some() {
        return;
    }
    let px = cmd.pixels_written.load(Ordering::Relaxed);
    log::debug!(
        "rasterize: prim={} verts={} tris={} segs={} wrote {} px rt_surf={:#x} rt={:#x} {}x{} tex={:#x} color={:#06x}",
        cmd.prim,
        cmd.vcount,
        cmd.tris.len(),
        cmd.seg_verts.len(),
        px,
        cmd.t.rt_surface,
        cmd.t.rt_addr,
        cmd.t.rt_width,
        cmd.t.rt_height,
        cmd.t.tex_addr,
        cmd.last_color.load(Ordering::Relaxed)
    );
}

/// Row-space granularity for work claiming: a unit of work is residue
/// class `s` — every row `r` with `r & (PLAN_MOD - 1) == s` for every
/// queued command. Workers claim classes from a shared cursor, so a
/// worker parked on a slow core simply takes fewer classes; each row is
/// still rendered by exactly one worker for the whole drain, which keeps
/// the output identical to the serial order no matter who claims what.
const PLAN_MOD: usize = 32;
pub(crate) const MAX_BANDS: usize = 16;

/// A generic band job published to the pool instead of a raster claim:
/// `f(ctx, band)` runs once per band in 0..nbands, claimed by whoever
/// wakes first — workers and the publisher share the counter. The ctx
/// pointer must stay valid until `inflight` drains — the same contract
/// the raster publish uses for its slices.
type BandJob = unsafe fn(usize, usize);

/// A persistent raster pool and streaming scheduler. `rasterize` appends
/// to a fixed-capacity slot ring and publishes with a `qlen` release
/// store — the enqueue is fully lock-free. Workers claim residue classes
/// by CAS-ing `cls_owner`, walk `cls_done` forward, and fold completions
/// into `items_done`, so queued draws render while the guest keeps
/// executing; `flush_raster` waits for the queue to drain fully. Within
/// a queue batch there are no cross-command hazards — the enqueue
/// overlap check flushes whenever a texture span meets a queued render
/// target — so the only ordering rule is that each residue class's
/// commands render in submission order. There is no batch barrier, so
/// the pool overlaps guest execution continuously. Single-producer: only
/// the emulation thread enqueues and flushes.
struct RasterPool {
    /// Command slots: `slots[i]` holds a leaked `Box<DrawCmd>` as usize,
    /// valid once `i < qlen`. The producer writes the slot then bumps
    /// `qlen` (Release), so a worker that observes `i < qlen` (Acquire)
    /// sees the pointer. Slots stay live until the flush reclaims them
    /// after `items_done` covers the whole batch — a claimed-but-
    /// unfinished item keeps `items_done` below target, so no box is
    /// ever freed while a worker renders it.
    slots: Vec<AtomicUsize>,
    /// Queue length — the only queue mutation workers observe.
    qlen: AtomicUsize,
    /// Completed (class, command) work items for the current queue.
    items_done: AtomicUsize,
    /// Per-residue-class claim cursor packed as `(batch_epoch << 32) |
    /// items_claimed`. The epoch is `rast_seq`: a flush reset bumps it
    /// before clearing `qlen`/cursors, so a claimant straddling the reset
    /// either sees a mismatched epoch or fails its claim CAS — it can
    /// never read recycled batch slots against a cleared cursor.
    cls_done: [AtomicU64; PLAN_MOD],
    /// Deferred-queue batch sequence, bumped once per flush reset —
    /// the epoch half of every `cls_done` cursor.
    rast_seq: AtomicU64,
    /// Per-class owner: 0 is free, otherwise the claimant's id (band
    /// 1..=nworkers, or MAIN_OWNER for the flush caller). CAS-claimed.
    cls_owner: [AtomicU8; PLAN_MOD],
    /// Published guest-memory view for the raster workers.
    bytes: AtomicUsize,
    nbytes: AtomicUsize,
    /// Band-job state — a cold path, a real mutex is fine.
    job: Mutex<JobShared>,
    /// Job epoch mirror so a mid-class worker yields without the lock.
    job_epoch: AtomicU64,
    /// Worker parking: serializes `go` waits with the producer's notify.
    /// The parked count lives in `parked_n` — an atomic incremented
    /// under this mutex before the claimable recheck — so producers can
    /// gate the notify lock-free: `parked_n == 0` proves no worker is
    /// waiting on a stale view.
    park: Mutex<()>,
    /// Count of workers parked on `go`, mirrored lock-free (writes are
    /// under `park` before the claimable recheck).
    parked_n: AtomicU32,
    go: Condvar,
    /// Drain barrier: `dmu` pairs `done` for the queue-drain wait; the
    /// last folder takes `dmu` briefly to notify. A condvar binds to
    /// one mutex — the band-job join gets its own pair.
    dmu: Mutex<()>,
    done: Condvar,
    job_done: Condvar,
    /// Spawned worker count (bands 1..=nworkers; the caller is band 0).
    nworkers: usize,
    /// Per-worker wall time of the previous claim run (index = worker
    /// id); diagnostic for THESEUS_FLUSH_PROF.
    band_ns: [AtomicU64; MAX_BANDS],
}

/// `cls_owner` value for the `flush_raster` caller; workers use their
/// band number (1..=nworkers) and 0 means free.
const MAIN_OWNER: u8 = u8::MAX;

/// Queue capacity per batch; hitting it just forces an early flush.
const QUEUE_CAP: usize = 4096;

struct JobShared {
    /// Band-job epoch; a worker runs a published job once per epoch.
    epoch: u64,
    f: Option<BandJob>,
    ctx: usize,
    /// Next unclaimed band index; both workers and the publisher claim
    /// from it, so a job self-completes even if some workers are still
    /// waking up.
    next: usize,
    nbands: usize,
    /// Bands currently executing on workers (the publisher's own claims
    /// run synchronously and aren't counted).
    inflight: usize,
}

impl RasterPool {
    /// Any free residue class still has queued commands? The cursor is
    /// the low half of the packed `cls_done` word — a stale-epoch entry
    /// has a cursor at the old batch's end, so it fails the compare too.
    fn has_claimable(&self) -> bool {
        let q = self.qlen.load(Ordering::Acquire) as u32;
        (0..PLAN_MOD).any(|s| {
            (self.cls_done[s].load(Ordering::Acquire) as u32) < q
                && self.cls_owner[s].load(Ordering::Acquire) == 0
        })
    }

    /// The raster workers' view of guest memory, rebuilt per claim from
    /// the slice the last enqueue or flush published.
    fn mem(&self) -> PixMem<'static> {
        let bytes = self.bytes.load(Ordering::Acquire);
        let nbytes = self.nbytes.load(Ordering::Acquire);
        // SAFETY: the published slice is the guest memory image; it
        // outlives every render because a flush waits for `items_done`
        // to cover the queue before the publisher may drop or reuse it.
        let b = unsafe { std::slice::from_raw_parts(bytes as *const AtomicU8, nbytes) };
        PixMem {
            b,
            al2: bytes & 1 == 0,
        }
    }
}

fn raster_pool() -> &'static RasterPool {
    static POOL: LazyLock<&'static RasterPool> = LazyLock::new(|| {
        let k = ENV_KNOBS.par_threads.clamp(1, MAX_BANDS);
        let pool: &'static RasterPool = Box::leak(Box::new(RasterPool {
            slots: (0..QUEUE_CAP).map(|_| AtomicUsize::new(0)).collect(),
            qlen: AtomicUsize::new(0),
            items_done: AtomicUsize::new(0),
            cls_done: std::array::from_fn(|_| AtomicU64::new(0)),
            rast_seq: AtomicU64::new(0),
            cls_owner: std::array::from_fn(|_| AtomicU8::new(0)),
            bytes: AtomicUsize::new(0),
            nbytes: AtomicUsize::new(0),
            job: Mutex::new(JobShared {
                epoch: 0,
                f: None,
                ctx: 0,
                next: 0,
                nbands: 0,
                inflight: 0,
            }),
            job_epoch: AtomicU64::new(0),
            park: Mutex::new(()),
            parked_n: AtomicU32::new(0),
            go: Condvar::new(),
            dmu: Mutex::new(()),
            done: Condvar::new(),
            job_done: Condvar::new(),
            nworkers: k - 1,
            band_ns: Default::default(),
        }));
        for band in 1..k {
            std::thread::spawn(move || band_worker(pool, band as i32));
        }
        pool
    });
    *POOL
}

/// Claim a free residue class that still has queued commands. The
/// caller owns the class until it releases it — ownership is what
/// serializes a class's commands even though classes interleave.
fn claim_class(pool: &RasterPool, id: u8) -> Option<u32> {
    let q = pool.qlen.load(Ordering::Acquire) as u32;
    for off in 0..PLAN_MOD as u32 {
        let s = (id as u32 + off) % PLAN_MOD as u32;
        if (pool.cls_done[s as usize].load(Ordering::Acquire) as u32) < q
            && pool.cls_owner[s as usize]
                .compare_exchange(0, id, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            return Some(s);
        }
    }
    None
}

/// How many items a class owner claims per scan — bounds the pointer
/// stash and the band-job response latency.
const CLAIM_RUN: u32 = 2;

/// Render every queued command's residue class `s` in submission order
/// until caught up — commands that arrive mid-class are picked up too.
/// Releases the class at the queue end, or early when a band job is
/// waiting on this worker (`seen` tracks job epochs; the flush caller
/// passes `None` and never yields to jobs). Completion counts fold into
/// `items_done` per claimed run — a flush can only observe
/// `items_done == qlen * PLAN_MOD` after every claimant has folded, so
/// no command is ever reclaimed while still rendering.
fn run_class(pool: &'static RasterPool, id: u8, s: u32, m: PixMem, seen: Option<&mut u64>) {
    let s_idx = s as usize;
    let mut run_done = 0usize;
    let mut ptrs = [std::ptr::null::<DrawCmd>(); CLAIM_RUN as usize];
    loop {
        if run_done != 0 {
            let total = pool.items_done.fetch_add(run_done, Ordering::AcqRel) + run_done;
            run_done = 0;
            if total >= pool.qlen.load(Ordering::Acquire) * PLAN_MOD {
                let _g = pool.dmu.lock().unwrap_or_else(|e| e.into_inner());
                pool.done.notify_all();
            }
        }
        if pool.cls_owner[s_idx].load(Ordering::Acquire) != id {
            // A completed flush reset the cursors; a new owner may
            // already hold this class — do not touch it.
            return;
        }
        let job_waiting = seen
            .as_ref()
            .is_some_and(|v| **v < pool.job_epoch.load(Ordering::Acquire));
        // Snapshot the batch epoch before `qlen`: a flush reset clears
        // `qlen` first, then bumps `rast_seq`, then rewrites the packed
        // cursors — so a new-epoch `e0` can never pair with the old
        // length, and a cursor whose epoch half moved fails both the
        // compare and the CAS. Without this, a stale `q` paired with a
        // reset cursor claims slots still holding recycled boxes.
        let e0 = pool.rast_seq.load(Ordering::Acquire);
        let q = pool.qlen.load(Ordering::Acquire) as u32;
        let v = pool.cls_done[s_idx].load(Ordering::Acquire);
        let i = v as u32;
        if job_waiting || (v >> 32) != e0 || i >= q {
            pool.cls_owner[s_idx].store(0, Ordering::Release);
            return;
        }
        let n = (q - i).min(CLAIM_RUN);
        // Commit the claim only if the packed cursor is unchanged — a
        // reset rewrites (epoch, cursor) under the same word.
        if pool.cls_done[s_idx]
            .compare_exchange(
                v,
                (e0 << 32) | (i + n) as u64,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            pool.cls_owner[s_idx].store(0, Ordering::Release);
            return;
        }
        // SAFETY: slot k holds a live `Box<DrawCmd>` until the flush
        // reclaims the batch, which requires this run's fold above —
        // the pointers stay live.
        for (d, k) in ptrs.iter_mut().zip(i..i + n) {
            *d = pool.slots[k as usize].load(Ordering::Relaxed) as *const DrawCmd;
        }
        for &p in &ptrs[..n as usize] {
            render_band(unsafe { &*p }, m, s as i32);
        }
        run_done += n as usize;
    }
}

/// Steal one raster residue class and render it: how a stalled
/// emulation thread helps drain the queue it's waiting on. Class
/// claiming is a CAS open to any thread, `pool.mem()` is the last
/// published guest-memory view, and `None` for `seen` means the claim
/// never yields to a band job — the same contract `drain_queued`'s
/// MAIN_OWNER claimant uses.
fn steal_raster_class() -> bool {
    let pool = raster_pool();
    match claim_class(pool, MAIN_OWNER) {
        Some(s) => {
            run_class(pool, MAIN_OWNER, s, pool.mem(), None);
            true
        }
        None => false,
    }
}

/// One pool worker: takes either the published band job or a free raster
/// class, preferring the job since its publisher blocks on it.
fn band_worker(pool: &'static RasterPool, band: i32) {
    let mut seen = 0u64;
    loop {
        if pool.job_epoch.load(Ordering::Acquire) > seen {
            let job = {
                let j = pool.job.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(f) = j.f
                    && seen < j.epoch
                {
                    let ctx = j.ctx;
                    seen = j.epoch;
                    Some((f, ctx, j.epoch))
                } else {
                    // The job already ran to completion — mark it seen
                    // so the epoch check stops firing.
                    seen = j.epoch;
                    None
                }
            };
            if let Some((f, ctx, epoch)) = job {
                let t0 = ENV_KNOBS.flush_prof.then(std::time::Instant::now);
                // Claim bands until the counter runs out — whoever wakes
                // first does the work, so a slow wake can't stall the
                // publisher. `inflight` covers a claimed band until its
                // `f` returns, so the publisher's join can't drop `ctx`
                // while it runs. The epoch check stops this worker
                // claiming a NEW job's band with the OLD job's ctx if a
                // publish lands between the snapshot and the claim.
                loop {
                    let b = {
                        let mut j = pool.job.lock().unwrap_or_else(|e| e.into_inner());
                        if j.epoch != epoch || j.next >= j.nbands {
                            None
                        } else {
                            let b = j.next;
                            j.next += 1;
                            j.inflight += 1;
                            Some(b)
                        }
                    };
                    let Some(b) = b else { break };
                    // SAFETY: the publisher stays in `run_bands` until
                    // `inflight` reaches zero, so ctx outlives this call.
                    unsafe { f(ctx, b) };
                    let mut j = pool.job.lock().unwrap_or_else(|e| e.into_inner());
                    j.inflight -= 1;
                    if j.inflight == 0 {
                        pool.job_done.notify_one();
                    }
                }
                if let Some(t0) = t0 {
                    pool.band_ns[band as usize]
                        .store(t0.elapsed().as_nanos() as u64, Ordering::Relaxed);
                }
            }
            continue;
        }
        if let Some(s) = claim_class(pool, band as u8) {
            let m = pool.mem();
            if ENV_KNOBS.flush_prof {
                let t0 = std::time::Instant::now();
                run_class(pool, band as u8, s, m, Some(&mut seen));
                pool.band_ns[band as usize]
                    .store(t0.elapsed().as_nanos() as u64, Ordering::Relaxed);
            } else {
                run_class(pool, band as u8, s, m, Some(&mut seen));
            }
            continue;
        }
        // A flip-time band job typically lands tens of µs after the
        // drain that precedes it, and a parked wake costs far more —
        // spin briefly so the imminent job is caught without the
        // sleep/wake round trip. `has_claimable` scans all 32 classes
        // (~64 atomic loads on lines claimers CAS), so it polls every
        // 128th iteration — roughly the old ~1µs cadence at the now
        // cheaper ~10ns/iter; a clock read runs every 1024th.
        let spin = std::time::Instant::now();
        let mut spin_n = 0u32;
        while pool.job_epoch.load(Ordering::Acquire) <= seen
            && !(spin_n.is_multiple_of(128) && pool.has_claimable())
            && !(spin_n.is_multiple_of(1024)
                && spin.elapsed() >= std::time::Duration::from_micros(400))
        {
            spin_n += 1;
            std::hint::spin_loop();
        }
        // Park — serialized with the producer's notify under `park`, so
        // a wakeup can't slip between the work recheck and the wait.
        // The parked count goes up BEFORE the recheck: a producer that
        // then reads `parked_n == 0` knows this worker hasn't checked yet
        // and must see the new work — no lost wakeup.
        let p = pool.park.lock().unwrap_or_else(|e| e.into_inner());
        pool.parked_n.fetch_add(1, Ordering::Relaxed);
        if pool.job_epoch.load(Ordering::Acquire) > seen || pool.has_claimable() {
            pool.parked_n.fetch_sub(1, Ordering::Relaxed);
            drop(p);
            continue;
        }
        let _p = pool.go.wait(p).unwrap_or_else(|e| e.into_inner());
        pool.parked_n.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Run `job` on the pool's workers (bands 1..=nworkers) plus the caller
/// (band 0), then join. Replaces the per-call `thread::scope` the bulk
/// fill/conversion paths used to pay for each frame.
pub(crate) fn run_bands(job: BandJob, ctx: usize) {
    let pool = raster_pool();
    {
        let mut j = pool.job.lock().unwrap_or_else(|e| e.into_inner());
        j.f = Some(job);
        j.ctx = ctx;
        j.next = 0;
        j.nbands = pool.nworkers + 1;
        j.inflight = 0;
        j.epoch += 1;
        pool.job_epoch.store(j.epoch, Ordering::Release);
    }
    {
        let _p = pool.park.lock().unwrap_or_else(|e| e.into_inner());
        pool.go.notify_all();
    }
    // Claim bands the same way workers do — if a worker is still waking
    // up, its share gets done here instead of stalling the join on a
    // sleeping thread.
    loop {
        let b = {
            let mut j = pool.job.lock().unwrap_or_else(|e| e.into_inner());
            if j.next >= j.nbands {
                None
            } else {
                let b = j.next;
                j.next += 1;
                Some(b)
            }
        };
        let Some(b) = b else { break };
        // SAFETY: ctx is owned by this call's caller and outlives the
        // join below.
        unsafe { job(ctx, b) };
    }
    // Join the bands a worker managed to claim before the counter ran
    // out; each stays in `inflight` until its `f` returns.
    let mut j = pool.job.lock().unwrap_or_else(|e| e.into_inner());
    while j.inflight > 0 {
        j = pool.job_done.wait(j).unwrap_or_else(|e| e.into_inner());
    }
    j.f = None;
}

/// Drain the deferred raster queue: every worker (including the caller)
/// claims row-residue classes off the shared cursor until exhausted, so
/// slow or descheduled workers just take fewer classes. Each row is
/// rendered by exactly one claimant for the whole drain, so the parallel
/// result is identical to the serial draw order. Runs before any
/// host-side surface read or write and at every flip, the points where
/// the guest could observe or mutate the render targets.
/// THESEUS_FLUSH_STATS=1 accumulates (calls, backlog sum, drain ns) per
/// flush callsite and prints the table every ~5 s — diagnostic for which
/// surface-observation points still find queued work.
pub(crate) fn flush_raster_at(mem: &mut Memory, site: &'static str) {
    if !ENV_KNOBS.flush_stats {
        flush_raster(mem);
        return;
    }
    struct Stat {
        calls: AtomicU64,
        backlog: AtomicU64,
        ns: AtomicU64,
    }
    static STATS: LazyLock<Mutex<HashMap<&'static str, Stat>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    static LAST: AtomicU64 = AtomicU64::new(0);
    let pool = raster_pool();
    let q0 = pool.qlen.load(Ordering::Acquire) as u64;
    let done0 = pool.items_done.load(Ordering::Acquire) as u64;
    let t0 = std::time::Instant::now();
    flush_raster(mem);
    let ns = t0.elapsed().as_nanos() as u64;
    let drained = q0.saturating_sub(done0 / PLAN_MOD as u64);
    {
        let mut g = STATS.lock().unwrap_or_else(|e| e.into_inner());
        let s = g.entry(site).or_insert_with(|| Stat {
            calls: AtomicU64::new(0),
            backlog: AtomicU64::new(0),
            ns: AtomicU64::new(0),
        });
        s.calls.fetch_add(1, Ordering::Relaxed);
        s.backlog.fetch_add(drained, Ordering::Relaxed);
        s.ns.fetch_add(ns, Ordering::Relaxed);
    }
    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let prev = LAST.load(Ordering::Relaxed);
    if epoch < prev + 5
        || LAST
            .compare_exchange(prev, epoch, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let g = STATS.lock().unwrap_or_else(|e| e.into_inner());
    let mut rows: Vec<String> = g
        .iter()
        .map(|(k, s)| {
            format!(
                "{k}: calls={} backlog={} ns={}",
                s.calls.swap(0, Ordering::Relaxed),
                s.backlog.swap(0, Ordering::Relaxed),
                s.ns.swap(0, Ordering::Relaxed)
            )
        })
        .collect();
    rows.sort();
    let ok = DEFER_OK.swap(0, Ordering::Relaxed);
    log::warn!(
        "flushstats {} | defer_ok={} defer_busy={} defer_early={} miss={} stale={} qlen={} pend={} enq_qlen={:.0} enq_pend={:.0} prod_ms={}",
        rows.join(" | "),
        ok,
        DEFER_BUSY.swap(0, Ordering::Relaxed),
        DEFER_EARLY.swap(0, Ordering::Relaxed),
        DEFER_MISS.swap(0, Ordering::Relaxed),
        DEFER_STALE.swap(0, Ordering::Relaxed),
        raster_pool().qlen.load(Ordering::Relaxed),
        PEND_SEQ.load(Ordering::Relaxed) - PEND_DONE.load(Ordering::Relaxed),
        DEFER_QLEN.swap(0, Ordering::Relaxed) as f64 / ok.max(1) as f64,
        DEFER_PEND.swap(0, Ordering::Relaxed) as f64 / ok.max(1) as f64,
        PROD_BUSY_NS.swap(0, Ordering::Relaxed) / 1_000_000,
    );
    log::warn!(
        "flushstats fills: calls={} haz={} copy={} w={} r={}",
        FILL_CALLS.swap(0, Ordering::Relaxed),
        FILL_HAZ.swap(0, Ordering::Relaxed),
        FILL_HAZ_COPY.swap(0, Ordering::Relaxed),
        FILL_HAZ_W.swap(0, Ordering::Relaxed),
        FILL_HAZ_R.swap(0, Ordering::Relaxed)
    );
}

pub(crate) fn flush_raster(mem: &mut Memory) {
    // Fast path: no producer job in flight and nothing queued means the
    // queue already reflects every submitted draw — the whole
    // barrier/drain round-trip is a no-op. Blt/Lock hazard flushes fire
    // thousands of times a second; without this they each pay a
    // producer_barrier wait (a mid-expand draw) for nothing.
    // DONE==SEQ is stable once true (the producer only raises DONE, and
    // the emulation thread — the only ProdJob sender — is in this call),
    // and it implies PENDING_ACTIVE can't be set by a finished job.
    if PEND_DONE.load(Ordering::Acquire) == PEND_SEQ.load(Ordering::Acquire)
        && raster_pool().qlen.load(Ordering::Acquire) == 0
        && !PENDING_ACTIVE.load(Ordering::Acquire)
    {
        return;
    }
    // Drain what is already queued BEFORE waiting on the producer's
    // in-flight expansion: the drain's locked re-verify tolerates
    // mid-drain pushes (span registration and reclaim share SUBMIT_LOCK),
    // so the queue drain overlaps the producer tail instead of yielding
    // through it. Only once the queue is momentarily empty does the
    // barrier wait for whatever the producer still holds.
    // On the producer (a queue-cap or hazard flush mid-job) there is no
    // tail to wait on — the job being processed IS the in-flight count —
    // so a drain-and-return is the whole answer; looping would spin on a
    // PEND_DONE that only this call's return can advance.
    let is_producer = IS_PRODUCER.with(|c| c.get());
    loop {
        // The held-back pending draw is part of the queue logically —
        // anything that observes the queue must see it first. Under the
        // producer pipeline the pending draw lives on the producer and
        // the barrier below closes it; this is for the inline paths.
        close_pending(mem);
        drain_queued(mem);
        // Commands pushed after the last drain's reclaim start a fresh
        // batch — go drain them without paying a producer wait.
        if raster_pool().qlen.load(Ordering::Acquire) != 0 {
            continue;
        }
        if is_producer {
            return;
        }
        // Empty queue + no job in flight + nothing pending = every
        // submitted draw rendered. A DONE==SEQ read still can't have a
        // queued cmd: a push publishes the slot before its job's DONE
        // bump.
        if PEND_DONE.load(Ordering::Acquire) == PEND_SEQ.load(Ordering::Acquire)
            && !PENDING_ACTIVE.load(Ordering::Acquire)
        {
            return;
        }
        // Waits for the pipeline's tail and pushes the held-back draw —
        // the next pass drains whatever those jobs queued.
        producer_barrier(mem);
    }
}

/// Deferred-present enqueue: push a class-strided copy of the back
/// buffer's pixels into a free stage slot. The copy is dispatched
/// through the producer's ordered channel — it must land after every
/// draw the frame already dispatched, or the stage snapshots an early
/// cut of the draw stream (a frame whose world pass was still expanding
/// presents as just the clear color). A direct queue push completes a
/// frame sooner but races that backlog; the seq-ordered channel puts the
/// copy behind it, and `defer_take` already tolerates the resulting lag
/// by presenting the newest completed stage. On the no-producer path
/// every draw is pushed on this thread before the flip, so a direct
/// `submit_fill` is already correctly ordered.
/// Returns false when deferral can't run — no parallel workers or no
/// streaming queue — and the caller falls back to the synchronous
/// drain-and-present path. A `busy` target slot does NOT fall back: its
/// copy is still mid-queue, so the enqueue picks any later free slot,
/// and with every slot busy the flip is still owned by the deferred
/// path — `defer_take` presents the newest completed stage or nothing.
/// Draining here would only stall the emulation thread and stale-mark
/// the very copies about to complete: the in-flight copies are already
/// queued, and QUEUE_CAP/PENDING_CAP bound the guest's lead either way.
pub(crate) fn defer_flip_copy(
    mem: &mut Memory,
    addr: u32,
    pitch: u32,
    row_bytes: u32,
    rows: u32,
    frame: u64,
) -> bool {
    if ENV_KNOBS.no_defer || ENV_KNOBS.no_stream || ENV_KNOBS.par_threads <= 1 {
        DEFER_EARLY.fetch_add(1, Ordering::Relaxed);
        return false;
    }
    // The frame's own slot is the first pick, but any free slot works —
    // `defer_take` scans the whole ring and orders by frame number. A
    // busy slot's copy is still in flight; a fully busy ring means the
    // raster is ~STAGES frames behind, so skip this enqueue (the next
    // flip retries) instead of forcing a synchronous drain.
    let n = STAGES.len();
    let mut free = None;
    for k in 0..n {
        let s = &STAGES[(frame as usize + k) % n];
        if s.busy.load(Ordering::Acquire) == 0 {
            free = Some(s);
            break;
        }
    }
    let Some(stage) = free else {
        DEFER_BUSY.fetch_add(1, Ordering::Relaxed);
        return true;
    };
    DEFER_OK.fetch_add(1, Ordering::Relaxed);
    if ENV_KNOBS.flush_stats {
        DEFER_QLEN.fetch_add(
            raster_pool()
                .qlen
                .load(Ordering::Acquire)
                .saturating_sub(raster_pool().items_done.load(Ordering::Acquire) / PLAN_MOD)
                as u64,
            Ordering::Relaxed,
        );
        DEFER_PEND.fetch_add(
            PEND_SEQ.load(Ordering::Relaxed) - PEND_DONE.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
    }
    {
        let need = rows as usize * row_bytes as usize;
        let mut buf = stage.buf.lock().unwrap_or_else(|e| e.into_inner());
        if buf.len() < need {
            buf.resize_with(need, || AtomicU8::new(0));
        }
    }
    stage.done.store(0, Ordering::Relaxed);
    stage.busy.store(frame, Ordering::Release);
    let cmd = DrawCmd {
        prim: 0,
        fvf: 0,
        vcount: 0,
        t: RastTargets::default(),
        zbuf_addr: 0,
        zbuf_mask: 0,
        zstride: 0,
        stride: 0,
        tris: Vec::new(),
        seg_verts: Vec::new(),
        cls_tris: Vec::new(),
        cls_off: [0; PLAN_MOD + 1],
        fill: None,
        copy: Some(CopyJob {
            addr,
            pitch,
            row_bytes,
            rows,
            frame,
            stage,
        }),
        min_y: 0,
        max_y: rows as i32,
        pixels_written: AtomicU32::new(0),
        last_color: AtomicU32::new(0),
        probe_hit: AtomicBool::new(false),
        probe_miss: AtomicBool::new(false),
    };
    if ENV_KNOBS.no_producer {
        submit_fill(mem, cmd, (Vec::new(), Vec::new()));
    } else {
        wait_backpressure();
        dispatch_job(mem, ProdJob::Cmd(Box::new(cmd), (Vec::new(), Vec::new())));
    }
    true
}

/// Queue a same-format surface blit as a class-partitioned row-copy job:
/// per-class order places its writes after every earlier-queued command's
/// writes to those rows and before every later one's, so the blit takes
/// exactly the pipeline position a synchronous copy would — without
/// draining the queue the way a direct `blit_copy` flush does. `row0` is
/// the destination's absolute first covered row, the same residue key
/// draws bucket by. `src_row0` is the source surface's absolute first
/// covered row — when it matches `row0`'s residue mod PLAN_MOD the
/// copy's reads run in the same classes its writers did, so the hazard
/// check can skip the drain. Returns false when the deferred raster
/// pipeline is off — the caller falls back to the synchronous copy.
pub(crate) fn defer_blit(
    mem: &mut Memory,
    src: u32,
    src_row0: u32,
    src_pitch: u32,
    dst: u32,
    dst_pitch: u32,
    row0: u32,
    row_bytes: u32,
    rows: u32,
    bpp: u32,
    key: Option<(u32, u32)>,
) -> bool {
    if ENV_KNOBS.par_threads <= 1 || row_bytes == 0 || rows == 0 {
        return false;
    }
    let cmd = DrawCmd {
        prim: 0,
        fvf: 0,
        vcount: 0,
        t: RastTargets::default(),
        zbuf_addr: 0,
        zbuf_mask: 0,
        zstride: 0,
        stride: 0,
        tris: Vec::new(),
        seg_verts: Vec::new(),
        cls_tris: Vec::new(),
        cls_off: [0; PLAN_MOD + 1],
        fill: Some(vec![FillJob {
            addr: dst,
            pitch: dst_pitch,
            row_bytes,
            rows,
            row0,
            mode: FillMode::Copy {
                src,
                src_row0,
                src_pitch,
                bpp,
                key,
            },
        }]),
        copy: None,
        min_y: 0,
        max_y: rows as i32,
        pixels_written: AtomicU32::new(0),
        last_color: AtomicU32::new(0),
        probe_hit: AtomicBool::new(false),
        probe_miss: AtomicBool::new(false),
    };
    // Write span: a queued draw sampling these rows must land its reads
    // first (submit_fill hazards it). Read span: a queued writer of the
    // source must flush only when the copy's row partition is offset
    // from the source's — aligned copies already read each src row in
    // the same class its writers ran in.
    let w = dst..dst.saturating_add(rows * dst_pitch);
    let r = src..src.saturating_add(rows * src_pitch);
    let r_unord = (row0 ^ src_row0) & (PLAN_MOD as u32 - 1) != 0;
    if ENV_KNOBS.no_producer {
        submit_fill(mem, cmd, (vec![w], vec![(r, r_unord)]));
    } else {
        // Cmd jobs skip the Draw path's expansion queue but still count
        // toward the pending backlog — without backpressure a blit flood
        // (the menu redraws via thousands of BltFast calls) can race the
        // guest millions of jobs ahead of the submitter, so a Lock/flip
        // flush then has to drain the whole backlog while the guest
        // waits on it.
        wait_backpressure();
        dispatch_job(
            mem,
            ProdJob::Cmd(Box::new(cmd), (vec![w], vec![(r, r_unord)])),
        );
    }
    true
}

/// The newest fully-copied deferred stage not yet presented, if its
/// geometry matches the live back buffer. Marks the frame presented on
/// success — a stage skipped for a size mismatch stays presentable for
/// a caller whose buffer still matches it. A miss after a successful
/// `defer_flip_copy` presents nothing; the next take catches up.
pub(crate) fn defer_take(row_bytes: u32, rows: u32) -> Option<(&'static Stage, u64)> {
    let presented = DEFER_PRESENTED.load(Ordering::Relaxed);
    let mut best: Option<(&'static Stage, u64)> = None;
    let mut stale = 0u32;
    for s in STAGES.iter() {
        let r = s.ready.load(Ordering::Acquire);
        if r > presented
            && s.stage_rows.load(Ordering::Relaxed) == rows
            && s.stage_row_bytes.load(Ordering::Relaxed) == row_bytes
            && best.is_none_or(|(_, b)| r > b)
        {
            best = Some((s, r));
        }
        if r != 0 && r <= presented {
            stale += 1;
        }
    }
    if let Some((_, r)) = best {
        DEFER_PRESENTED.store(r, Ordering::Relaxed);
    } else {
        DEFER_MISS.fetch_add(1, Ordering::Relaxed);
        DEFER_STALE.fetch_add(stale as u64, Ordering::Relaxed);
    }
    best
}

/// A synchronous present already showed this frame — staged copies of
/// anything older must stay unpresented or the screen would regress to
/// an earlier frame.
pub(crate) fn defer_mark(frame: u64) {
    DEFER_PRESENTED.fetch_max(frame, Ordering::Relaxed);
}

/// Drain every queued command — serial or parallel per the thread count —
/// and reclaim the batch. A no-op when the queue is empty.
fn drain_queued(mem: &mut Memory) {
    // Blt/Lock hazard flushes fire ~20k times a second against an
    // almost-always-empty queue — the whole drain/reclaim path below is
    // a no-op when nothing is queued (the span lists were cleared by the
    // last real drain).
    if raster_pool().qlen.load(Ordering::Acquire) == 0 {
        return;
    }
    let m = PixMem::new(mem.bytes);
    let k = ENV_KNOBS.par_threads.clamp(1, MAX_BANDS) as i32;
    if k <= 1 {
        // The serial path enqueues nothing; drain defensively.
        let pool = raster_pool();
        let _g = SUBMIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let n = pool.qlen.load(Ordering::Relaxed);
        let cmds: Vec<*mut DrawCmd> = (0..n)
            .map(|i| pool.slots[i].load(Ordering::Relaxed) as *mut DrawCmd)
            .collect();
        // `qlen` must be cleared before the epoch bump: a claimant reads
        // `rast_seq` then `qlen`, so an epoch it sees must never pair with
        // the old queue length.
        pool.qlen.store(0, Ordering::Relaxed);
        let seq = pool.rast_seq.fetch_add(1, Ordering::AcqRel) + 1;
        for s in 0..PLAN_MOD {
            pool.cls_done[s].store(seq << 32, Ordering::Relaxed);
            pool.cls_owner[s].store(0, Ordering::Relaxed);
        }
        pool.items_done.store(0, Ordering::Relaxed);
        d3d_state()
            .raster_rt_spans
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        d3d_state()
            .raster_tex_spans
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        drop(_g);
        for &p in &cmds {
            render_band(unsafe { &*p }, m, -1);
        }
        for &p in &cmds {
            let mut b = unsafe { Box::from_raw(p) };
            finish_draw(&b);
            recycle_verts(&mut b);
            CMD_BOX_POOL.with(|pool| {
                let mut pool = pool.borrow_mut();
                if pool.len() < QUEUE_CAP {
                    pool.push(Box::into_raw(b));
                }
            });
        }
        return;
    }
    let pool = raster_pool();
    pool.bytes.store(m.b.as_ptr() as usize, Ordering::Relaxed);
    pool.nbytes.store(m.b.len(), Ordering::Relaxed);
    {
        // Wake every parked worker — anything still queued is claimable
        // now. Notified under `park` so a waiter's recheck sees it; the
        // SeqCst fence orders the `bytes`/`nbytes` stores before the
        // parked-count check (same Dekker pair as `ready_post`).
        std::sync::atomic::fence(Ordering::SeqCst);
        if pool.parked_n.load(Ordering::Acquire) != 0 {
            let _p = pool.park.lock().unwrap_or_else(|e| e.into_inner());
            pool.go.notify_all();
        }
    }
    // Backlog and wall time at flush entry, for THESEUS_FLUSH_PROF
    // diagnostics — the clock reads are skipped when it's off.
    let t0 = ENV_KNOBS.flush_prof.then(std::time::Instant::now);
    let qlen_at_flush = (pool.qlen.load(Ordering::Acquire) * PLAN_MOD
        - pool.items_done.load(Ordering::Acquire))
        / PLAN_MOD;
    // Work the queue as an extra claimant until it drains. The producer
    // may still be appending commands submitted before the barrier, so
    // the exit check re-verifies under SUBMIT_LOCK: a push sneaking in
    // between `items_done` reaching the target and the reclaim would
    // otherwise be collected unrendered.
    let submit_guard = loop {
        while let Some(s) = claim_class(pool, MAIN_OWNER) {
            run_class(pool, MAIN_OWNER, s, m, None);
        }
        {
            let g = SUBMIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            if pool.items_done.load(Ordering::Acquire)
                >= pool.qlen.load(Ordering::Acquire) * PLAN_MOD
            {
                break g;
            }
        }
        // A class can become claimable mid-drain without any `done`
        // notify — the producer pushing after a class owner released,
        // or an owner releasing early. Spin briefly on the next fold or
        // push so this claimant picks that work up instead of sleeping
        // to the drain's end.
        let d0 = pool.items_done.load(Ordering::Acquire);
        let q0 = pool.qlen.load(Ordering::Acquire);
        let mut spins = 0u32;
        while pool.items_done.load(Ordering::Acquire) == d0
            && pool.qlen.load(Ordering::Acquire) == q0
            && spins < 8192
        {
            std::hint::spin_loop();
            spins += 1;
        }
        if spins < 8192 {
            continue;
        }
        // The check-and-wait runs under `dmu`, and the last folder
        // notifies under `dmu`, so the completion signal can't be lost.
        let g = pool.dmu.lock().unwrap_or_else(|e| e.into_inner());
        if pool.items_done.load(Ordering::Acquire) >= pool.qlen.load(Ordering::Acquire) * PLAN_MOD {
            // Likely done — loop around to the locked re-verify.
            drop(g);
            continue;
        }
        drop(pool.done.wait(g).unwrap_or_else(|e| e.into_inner()));
    };
    // THESEUS_FLUSH_PROF reports where drain time goes: the caller's
    // claim loop vs the join wait for the other workers.
    if let Some(t0) = t0 {
        let t_flush = t0.elapsed();
        pool.band_ns[0].store(t_flush.as_nanos() as u64, Ordering::Relaxed);
        static N: AtomicU32 = AtomicU32::new(0);
        static FLUSH_NS: AtomicU32 = AtomicU32::new(0);
        static QLEN: AtomicU32 = AtomicU32::new(0);
        let fl = FLUSH_NS.fetch_add(t_flush.as_nanos() as u32, Ordering::Relaxed)
            + t_flush.as_nanos() as u32;
        let ql = QLEN.fetch_add(qlen_at_flush as u32, Ordering::Relaxed) + qlen_at_flush as u32;
        let n = N.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_multiple_of(300) {
            let times: Vec<u64> = pool.band_ns[..k as usize]
                .iter()
                .map(|a| a.load(Ordering::Relaxed) / 1000)
                .collect();
            let neon_px = NEON_PX.swap(0, Ordering::Relaxed);
            let scalar_px = SCALAR_PX.swap(0, Ordering::Relaxed);
            log::warn!(
                "flushprof n={n} flush={:.0}us qlen={:.1} workers={times:?}us neon_px={neon_px} scalar_px={scalar_px}",
                fl as f32 / 300.0 / 1000.0,
                ql as f32 / 300.0,
            );
            FLUSH_NS.store(0, Ordering::Relaxed);
            QLEN.store(0, Ordering::Relaxed);
        }
    }
    // Every item is complete — reclaim the slots and reset the batch.
    // `qlen` clears before the epoch bump: a claimant snapshots `rast_seq`
    // then `qlen`, so a new epoch can never pair with the old length —
    // and its claim CAS fails once the cursor's epoch half moved.
    // `submit_guard` keeps SUBMIT_LOCK held so a producer push can't
    // interleave with the reset; it registers its spans after the clear.
    let n = pool.qlen.load(Ordering::Relaxed);
    let cmds: Vec<*mut DrawCmd> = (0..n)
        .map(|i| pool.slots[i].load(Ordering::Relaxed) as *mut DrawCmd)
        .collect();
    pool.qlen.store(0, Ordering::Relaxed);
    let seq = pool.rast_seq.fetch_add(1, Ordering::AcqRel) + 1;
    for s in 0..PLAN_MOD {
        pool.cls_done[s].store(seq << 32, Ordering::Relaxed);
        pool.cls_owner[s].store(0, Ordering::Relaxed);
    }
    pool.items_done.store(0, Ordering::Relaxed);
    d3d_state()
        .raster_rt_spans
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    d3d_state()
        .raster_tex_spans
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    drop(submit_guard);
    for &p in &cmds {
        let mut b = unsafe { Box::from_raw(p) };
        finish_draw(&b);
        recycle_verts(&mut b);
        // Return the drained box to the pool for the next draw.
        CMD_BOX_POOL.with(|pool| {
            let mut pool = pool.borrow_mut();
            if pool.len() < QUEUE_CAP {
                pool.push(Box::into_raw(b));
            }
        });
    }
}

/// Return a completed draw's vertex buffers to the pools — capacity is
/// kept, contents discarded. Runs on the emulation thread at flush.
fn recycle_verts(b: &mut DrawCmd) {
    if let Some(cp) = &b.copy {
        // Reclaim only runs after the batch fully drained, so the copy
        // finished — but if the command was somehow consumed unrun,
        // clearing `busy` unblocks the stage slot for the next defer.
        cp.stage.done.store(0, Ordering::Relaxed);
        cp.stage.busy.store(0, Ordering::Relaxed);
    }
    let tri = std::mem::take(&mut b.tris);
    if tri.capacity() != 0 && tri.capacity() <= POOL_ELEM_CAP {
        TRI_VERT_POOL.with(|p| {
            let mut p = p.borrow_mut();
            if p.len() < VERT_POOL_CAP {
                p.push(tri);
            }
        });
    }
    let seg = std::mem::take(&mut b.seg_verts);
    if seg.capacity() != 0 && seg.capacity() <= POOL_ELEM_CAP {
        SEG_VERT_POOL.with(|p| {
            let mut p = p.borrow_mut();
            if p.len() < VERT_POOL_CAP {
                p.push(seg);
            }
        });
    }
    let cls = std::mem::take(&mut b.cls_tris);
    if cls.capacity() != 0 && cls.capacity() <= POOL_ELEM_CAP {
        CLS_POOL.with(|p| {
            let mut p = p.borrow_mut();
            if p.len() < VERT_POOL_CAP {
                p.push(cls);
            }
        });
    }
    // `tex_mips` is Arc-shared with the snapshot cache — it frees on
    // the last reference rather than returning to MIP_POOL.
}

/// Rasterize one queued command's scanlines for residue class `slot`
/// into the shared guest-memory view: rows `y & (PLAN_MOD-1) == slot`
/// (`slot < 0` renders every row — the serial path). Residue classes
/// interleave rather than forming contiguous bands so cheap (sky) and
/// expensive (street-level) scanlines spread across workers evenly;
/// identical inputs per claimant keep each row's output equal to the
/// serial render.
fn render_band(cmd: &DrawCmd, m: PixMem, slot: i32) {
    render_band_sel(cmd, m, slot, cfg!(target_arch = "aarch64"))
}

/// Apply one fill mode to a covered span — shared by the immediate
/// (rect-list or serial) Clear path and the queued fill's row slices.
fn apply_fill(buf: &mut [u8], mode: FillMode) {
    match mode {
        FillMode::Pat { pat, plen } => fill_pattern(buf, &pat[..plen as usize]),
        FillMode::Masked { val, mask, bpp } => {
            // Write only the depth field; a stencil or other trailing
            // field keeps its current value.
            for px in buf.chunks_exact_mut(bpp as usize) {
                let mut cur = 0u32;
                for (i, b) in px.iter().enumerate() {
                    cur |= (*b as u32) << (i * 8);
                }
                let v = (cur & !mask) | val;
                for (i, b) in px.iter_mut().enumerate() {
                    *b = (v >> (i * 8)) as u8;
                }
            }
        }
        // Deferred blits render in `render_fill`, which needs both the
        // source and destination rows — a lone dst buffer can't copy.
        FillMode::Copy { .. } => {}
    }
}

/// Copy one class's scanline slice of a deferred-present snapshot into
/// the stage buffer — the read side of `wr_range`'s split. The last
/// class to finish publishes the frame; every earlier command's rows
/// are already in guest memory (per-class order) and every later
/// command's rows come after.
fn render_copy(cp: &CopyJob, m: PixMem, slot: i32) {
    let (mut y, step, visits) = if slot < 0 {
        (0u32, 1u32, 1u32)
    } else {
        (slot as u32, PLAN_MOD as u32, PLAN_MOD as u32)
    };
    {
        let buf = cp.stage.buf.lock().unwrap_or_else(|e| e.into_inner());
        while y < cp.rows {
            let src = cp.addr.wrapping_add(y * cp.pitch);
            let n = cp.row_bytes as usize;
            if let Some(s) = m.b.get(src as usize..src as usize + n)
                && let Some(d) = buf.get(y as usize * n..y as usize * n + n)
            {
                // SAFETY: AtomicU8 is layout-identical to u8. Class
                // order guarantees no other thread reads or writes this
                // row right now: its writers are earlier commands in
                // this class, its next writers are later commands in
                // this class.
                let s = unsafe { &*(s as *const [AtomicU8] as *const [u8]) };
                // SAFETY: ditto — this class owns the destination row.
                let d = unsafe { std::slice::from_raw_parts_mut(d.as_ptr() as *mut u8, d.len()) };
                d.copy_from_slice(s);
            }
            y += step;
        }
    }
    // The final visit publishes the frame: `done`'s Release store
    // orders every class's row writes ahead of `ready`'s.
    if cp.stage.done.fetch_add(1, Ordering::AcqRel) + 1 == visits {
        cp.stage.stage_rows.store(cp.rows, Ordering::Relaxed);
        cp.stage
            .stage_row_bytes
            .store(cp.row_bytes, Ordering::Relaxed);
        cp.stage.ready.store(cp.frame, Ordering::Release);
        cp.stage.busy.store(0, Ordering::Release);
    }
}

/// Render a deferred clear: each job's rows are split across residue
/// classes exactly like a draw's scanlines, so the fill lands between
/// the queued draws before and after it with no extra synchronization.
fn render_fill(jobs: &[FillJob], m: PixMem, slot: i32) {
    for j in jobs {
        // Class `slot` owns destination rows `(row0 + y) ≡ slot` — the
        // same residue draws use for absolute rows — so partial-surface
        // jobs interleave with queued draws by absolute row, not by the
        // job's own row numbering.
        let (mut y, step) = if slot < 0 {
            (0, 1)
        } else {
            (
                (slot as u32 + PLAN_MOD as u32 - j.row0 % PLAN_MOD as u32) % PLAN_MOD as u32,
                PLAN_MOD as u32,
            )
        };
        while y < j.rows {
            if let FillMode::Copy {
                src,
                src_pitch,
                bpp,
                key,
                ..
            } = j.mode
            {
                let s = src.wrapping_add(y * src_pitch);
                let n = j.row_bytes as usize;
                if let Some(src) = m.b.get(s as usize..s as usize + n) {
                    // SAFETY: AtomicU8 is layout-identical to u8; class
                    // order makes this worker the only accessor of both
                    // rows right now (src reads are also class-ordered).
                    let src = unsafe { &*(src as *const [AtomicU8] as *const [u8]) };
                    m.wr_range(j.addr + y * j.pitch, n, |d| match key {
                        None => d.copy_from_slice(src),
                        Some((lo, hi)) => {
                            let bpp = bpp as usize;
                            for (sp, dp) in src.chunks_exact(bpp).zip(d.chunks_exact_mut(bpp)) {
                                let v = sp
                                    .iter()
                                    .enumerate()
                                    .fold(0u32, |v, (i, b)| v | (*b as u32) << (i * 8));
                                if !(lo..=hi).contains(&v) {
                                    dp.copy_from_slice(sp);
                                }
                            }
                        }
                    });
                }
            } else {
                m.wr_range(j.addr + y * j.pitch, j.row_bytes as usize, |buf| {
                    apply_fill(buf, j.mode)
                });
            }
            y += step;
        }
    }
}

/// Per-row span solve + interpolation bases, shared by the scalar and
/// NEON paths so both walk identical pixels. The `_b` fields are the
/// interpolated values at `px_lo`.
struct RowCtx {
    px_lo: i32,
    px_hi: i32,
    w0: f32,
    w1: f32,
    wsum_b: f32,
    unum_b: f32,
    vnum_b: f32,
    uaff_b: f32,
    vaff_b: f32,
    diff_b: (f32, f32, f32, f32),
    fog_f: Option<f32>,
}

#[inline]
fn row_setup(tri: &TriSetup, py: i32, t: &RastTargets) -> Option<RowCtx> {
    let py_f = py as f32 + 0.5;
    // Inside interval from the per-triangle bound lines: one fma per
    // constraint, then quantize and clip to the target. The bound
    // estimate carries ~2ulp of rounding vs the true crossing — the
    // same class of boundary ambiguity the old per-row division had —
    // and the weight test in the pixel loop stays the authority on
    // which boundary pixels are covered.
    let mut lo = f32::NEG_INFINITY;
    let mut hi = f32::INFINITY;
    for &(wc, ddy, invx) in tri.blo.iter().take(tri.nlo) {
        lo = lo.max(-(wc + ddy * py_f) * invx);
    }
    for &(wc, ddy, invx) in tri.bhi.iter().take(tri.nhi) {
        hi = hi.min(-(wc + ddy * py_f) * invx);
    }
    let mut covered = lo <= hi;
    for &(wc, ddy) in tri.flat.iter().take(tri.nfl) {
        covered &= wc + ddy * py_f >= 0.0;
    }
    let px_lo = (lo.ceil() as i32).max(tri.min_x);
    let px_hi = (hi.floor() as i32).min(tri.max_x - 1);
    if px_lo > px_hi || !covered {
        return None;
    }
    // Edge functions at the first inside pixel, evaluated directly
    // rather than stepped from a scan bound. Every interpolated
    // quantity is affine in x, so the pixel loop evaluates
    // `base + dx * grad` per pixel — the same one-fma cost as stepping
    // an accumulator, but without cross-pixel rounding drift (and it
    // is the form SIMD lanes evaluate).
    let w0 = tri.dw0dx * (px_lo as f32 + 0.5) + tri.dw0dy * py_f + tri.w0_const;
    let w1 = tri.dw1dx * (px_lo as f32 + 0.5) + tri.dw1dy * py_f + tri.w1_const;
    let a0 = w0 * tri.inv_area;
    let b0 = w1 * tri.inv_area;
    let g0 = 1.0 - a0 - b0;
    let (a, b, c) = (tri.a, tri.b, tri.c);
    let (dva, dvb, dvc) = (tri.dva, tri.dvb, tri.dvc);
    let wsum_b = a0 * a.w + b0 * b.w + g0 * c.w;
    // Under a uniform vertex w the row's w_sum never moves, so the
    // linear-fog factor is a row constant; other w keeps the per-pixel
    // evaluation.
    let fog_f = if t.fog_linear && tri.uniform_w && wsum_b != 0.0 {
        Some(((t.fog_end - 1.0 / wsum_b) / (t.fog_end - t.fog_start)).clamp(0.0, 1.0))
    } else {
        None
    };
    Some(RowCtx {
        px_lo,
        px_hi,
        w0,
        w1,
        wsum_b,
        unum_b: a0 * a.u_w + b0 * b.u_w + g0 * c.u_w,
        vnum_b: a0 * a.v_w + b0 * b.v_w + g0 * c.v_w,
        uaff_b: a0 * a.u + b0 * b.u + g0 * c.u,
        vaff_b: a0 * a.v + b0 * b.v + g0 * c.v,
        diff_b: (
            a0 * dva.0 + b0 * dvb.0 + g0 * dvc.0,
            a0 * dva.1 + b0 * dvb.1 + g0 * dvc.1,
            a0 * dva.2 + b0 * dvb.2 + g0 * dvc.2,
            a0 * dva.3 + b0 * dvb.3 + g0 * dvc.3,
        ),
        fog_f,
    })
}

/// THESEUS_FLUSH_PROF diagnostics: pixels emitted by the NEON kernel vs
/// the scalar path (draws that fail the NEON gate).
static NEON_PX: AtomicU64 = AtomicU64::new(0);
static SCALAR_PX: AtomicU64 = AtomicU64::new(0);

fn render_band_sel(cmd: &DrawCmd, m: PixMem, slot: i32, simd: bool) {
    #[cfg(not(target_arch = "aarch64"))]
    let _ = simd;
    if let Some(cp) = &cmd.copy {
        render_copy(cp, m, slot);
        return;
    }
    if let Some(jobs) = &cmd.fill {
        render_fill(jobs, m, slot);
        return;
    }
    let t = &cmd.t;
    // Whole-command residue test: if this class owns no scanline inside
    // the draw's row range, nothing below can write a pixel — skipping
    // here keeps the walk over every queued command cheap even when a
    // draw covers only a few rows.
    if slot >= 0 && cmd.min_y + ((slot - cmd.min_y) & (PLAN_MOD as i32 - 1)) >= cmd.max_y {
        return;
    }
    let (zbuf_addr, zbuf_mask, zstride, stride) =
        (cmd.zbuf_addr, cmd.zbuf_mask, cmd.zstride, cmd.stride);
    let probe = ENV_KNOBS.probe;
    let prof = ENV_KNOBS.flush_prof;
    // Per-pixel debug accounting accumulates locally and publishes once per
    // claim so the hot loop does no atomic traffic.
    let mut written = 0u32;
    let mut last = 0u32;
    let base_level = (t.tex_addr, t.tex_width, t.tex_height);
    // A claimed class visits only the tris bucketed for its rows —
    // submission order inside the bucket — instead of scanning the whole
    // list and missing ~31/32 of the visits. The serial pass walks the
    // list directly with step-1 rows.
    // On aarch64 the dominant texture*diffuse and SELECTARG1(TEXTURE)
    // RGB565+Z16 spans run through a 4-wide NEON kernel (dither and the
    // SRCALPHA/INVSRCALPHA blend pair are vectorized); anything with
    // other stage ops or blends, specular, a non-16-bit z-buffer, or a
    // probe stays on the scalar loop below. The context is draw-level,
    // so it is built once here rather than per triangle.
    #[cfg(target_arch = "aarch64")]
    let tex_only = t.color_op == 2 && t.color_arg1 == 2 && t.alpha_op == 2 && t.alpha_arg1 == 2;
    #[cfg(target_arch = "aarch64")]
    let fast = if simd
        && t.rt_bpp == 2
        && (t.tex_mod_diff || tex_only)
        && !t.uses_specular
        && (t.alpha_blend == 0 || matches!((t.src_blend, t.dst_blend), (5, 6) | (2, 2)))
        && (zbuf_addr == 0 || t.zbuf_bpp == 2)
        && probe.is_none()
    {
        let zm = if zbuf_mask == 0 { u32::MAX } else { zbuf_mask };
        // Every level `mip_pick` can return is the base or a `tex_mips`
        // entry; verifying all extents once lets the gather load raw.
        let lim = m.b.len() as u64;
        let fits = |ta: u32, w: u32, h: u32| ta as u64 + w as u64 * h as u64 * 2 <= lim;
        let tex_ok = t.tex_addr != 0
            && fits(base_level.0, base_level.1, base_level.2)
            && t.tex_mips.iter().all(|&(ta, w, h)| fits(ta, w, h));
        #[cfg(target_arch = "aarch64")]
        if ENV_KNOBS.neon_diag {
            static SEEN2: Mutex<Option<std::collections::HashSet<u32>>> = Mutex::new(None);
            let key = (t.mag_filter << 16)
                | (t.min_filter << 8)
                | t.tex_fmt as u32
                | (tex_only as u32) << 24;
            if SEEN2
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_or_insert_with(Default::default)
                .insert(key)
            {
                log::warn!(
                    "NEON ok mag={} min={} tfmt={} tex_only={} mips={}",
                    t.mag_filter,
                    t.min_filter,
                    t.tex_fmt,
                    tex_only,
                    t.tex_mips.len()
                );
            }
        }
        Some(neon::FastSpan {
            m,
            t,
            zbuf_addr,
            zbuf_mask,
            zshift: zm.trailing_zeros(),
            zmax: (zm >> zm.trailing_zeros()) as f64,
            need_zcur: matches!(t.zfunc, 2..=7) || !zbuf_mask != 0,
            base_level,
            tex_ok,
            flat: t.flat_shade,
            textured: t.tex_addr != 0,
            tex_only,
        })
    } else {
        None
    };
    #[cfg(target_arch = "aarch64")]
    if fast.is_none() && simd && probe.is_none() && ENV_KNOBS.neon_diag {
        // Deduped gate-failure dump: which input combination keeps this
        // draw on the scalar path.
        static SEEN: Mutex<Option<std::collections::HashSet<u64>>> = Mutex::new(None);
        let key = (t.rt_bpp as u64)
            | (t.tex_bpp as u64) << 4
            | (t.tex_mod_diff as u64) << 8
            | (t.uses_specular as u64) << 9
            | (t.alpha_blend as u64) << 10
            | (t.src_blend as u64) << 14
            | (t.dst_blend as u64) << 18
            | (t.zbuf_bpp as u64) << 22
            | (t.tex_fmt as u64) << 26
            | ((t.tex_addr != 0) as u64) << 30
            | (t.fog_linear as u64) << 31
            | (t.flat_shade as u64) << 32
            | (t.dither as u64) << 33;
        if SEEN
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(Default::default)
            .insert(key)
        {
            log::warn!(
                "NEON diag rt_bpp={} tex_bpp={} mod_diff={} spec={} ablend={} sb={} db={} zbpp={} tfmt={} tex={} fog={} flat={} dither={} cop={} ca1={:#x} ca2={:#x} aop={} aa1={:#x} aa2={:#x}",
                t.rt_bpp,
                t.tex_bpp,
                t.tex_mod_diff,
                t.uses_specular,
                t.alpha_blend,
                t.src_blend,
                t.dst_blend,
                t.zbuf_bpp,
                t.tex_fmt,
                t.tex_addr != 0,
                t.fog_linear,
                t.flat_shade,
                t.dither,
                t.color_op,
                t.color_arg1,
                t.color_arg2,
                t.alpha_op,
                t.alpha_arg1,
                t.alpha_arg2
            );
        }
    }
    let nt = if slot < 0 {
        cmd.tris.len()
    } else {
        let s = slot as usize;
        (cmd.cls_off[s + 1] - cmd.cls_off[s]) as usize
    };
    for k in 0..nt {
        let tri = if slot < 0 {
            &cmd.tris[k]
        } else {
            &cmd.tris[cmd.cls_tris[cmd.cls_off[slot as usize] as usize + k] as usize]
        };
        let (min_y, max_y) = (tri.min_y, tri.max_y);
        // First row >= min_y in this residue class: `(slot-min_y) mod
        // PLAN_MOD` is a mask because PLAN_MOD is a power of two. Bucket
        // membership already guarantees a class row inside the range.
        let first = if slot < 0 {
            min_y
        } else {
            min_y + ((slot - min_y) & (PLAN_MOD as i32 - 1))
        };
        if first >= max_y {
            continue;
        }
        let row_step = if slot < 0 { 1 } else { PLAN_MOD };

        // Everything below was derived once at enqueue — see tri_setup.
        let (a, b, c) = (tri.a, tri.b, tri.c);
        let (area, inv_area) = (tri.area, tri.inv_area);
        let (dw0dx, dw1dx) = (tri.dw0dx, tri.dw1dx);
        let uv_grad = tri.uv_grad;
        let const_w = tri.const_w;
        let tri_tex = tri.tri_tex;
        let (g_wsum, g_uw, g_vw, g_u, g_v) = (tri.g_wsum, tri.g_uw, tri.g_vw, tri.g_u, tri.g_v);
        let g_diff = tri.g_diff;

        let w_base = written;
        #[cfg(target_arch = "aarch64")]
        if let Some(fs) = &fast {
            // SAFETY: the kernel writes only this tri's covered rows
            // within the solved spans, through the same bounded `PixMem`
            // — identical span math to the scalar loop via `row_setup`.
            unsafe {
                fs.run_rows(
                    tri,
                    first,
                    max_y,
                    row_step,
                    stride,
                    zstride,
                    &mut written,
                    &mut last,
                )
            };
            if prof {
                NEON_PX.fetch_add((written - w_base) as u64, Ordering::Relaxed);
            }
            continue;
        }

        for py in (first..max_y).step_by(row_step) {
            // Row bases hoisted out of the pixel loop.
            let zrow = zbuf_addr.wrapping_add(py as u32 * zstride);
            let rtrow = t.rt_addr.wrapping_add(py as u32 * stride);
            let Some(r) = row_setup(tri, py, t) else {
                continue;
            };
            let (px_lo, px_hi) = (r.px_lo, r.px_hi);
            let w0 = r.w0;
            let w1 = r.w1;
            let wsum_b = r.wsum_b;
            let unum_b = r.unum_b;
            let vnum_b = r.vnum_b;
            let uaff_b = r.uaff_b;
            let vaff_b = r.vaff_b;
            let (dfr_b, dfg_b, dfb_b, dfa_b) = r.diff_b;
            let fog_f = r.fog_f;

            for px in px_lo..=px_hi {
                // Barycentric weights using sub-triangle areas, evaluated
                // at this pixel's center via the span gradients.
                let dxf = (px - px_lo) as f32;
                let w0 = w0 + dxf * dw0dx;
                let w1 = w1 + dxf * dw1dx;
                let w2 = area - w0 - w1;
                let alpha = w0 * inv_area;
                let beta = w1 * inv_area;
                let gamma = w2 * inv_area;
                let w_sum = wsum_b + dxf * g_wsum;
                let unum = unum_b + dxf * g_uw;
                let vnum = vnum_b + dxf * g_vw;
                let uaff = uaff_b + dxf * g_u;
                let vaff = vaff_b + dxf * g_v;
                let dfr = dfr_b + dxf * g_diff.0;
                let dfg = dfg_b + dxf * g_diff.1;
                let dfb = dfb_b + dxf * g_diff.2;
                let dfa = dfa_b + dxf * g_diff.3;

                // Depth is interpolated and tested up front so a z-fail
                // skips the texture fetch and shading below. The z-write
                // still happens only after the alpha test passes, keeping
                // D3D's alpha-then-depth order observable. When the func
                // always passes and nothing writes depth, the whole block
                // is dead — skip the interpolation and the buffer read.
                let z_in = zbuf_addr != 0
                    && (px as u32) < t.zbuf_width
                    && (py as u32) < t.zbuf_height
                    && (t.zwrite != 0 || t.zfunc < 8);
                let (z, zaddr, zcur) = if z_in {
                    let z = depth_to_field(alpha * a.z + beta * b.z + gamma * c.z, zbuf_mask);
                    let zaddr = zrow + px as u32 * t.zbuf_bpp;
                    // The current depth word is only live for a real test
                    // (func 2..=7) or to preserve non-depth bits on an
                    // always-pass write (e.g. D24S8 stencil); a NEVER func
                    // fails outright and a full-width mask leaves nothing
                    // to preserve.
                    let cur = if matches!(t.zfunc, 2..=7) || !zbuf_mask != 0 {
                        depth_read(m, zaddr, t.zbuf_bpp)
                    } else {
                        0
                    };
                    if !z_passes(t.zfunc, z, cur & zbuf_mask) {
                        if let Some((x, y, w, h)) = probe
                            && !cmd.probe_hit.load(Ordering::Relaxed)
                            && !cmd.probe_miss.load(Ordering::Relaxed)
                            && (x..=x + w).contains(&px)
                            && (y..=y + h).contains(&py)
                        {
                            cmd.probe_miss.store(true, Ordering::Relaxed);
                            log::warn!(
                                "rasterize probe miss: z-test tex={:#x} px=({},{}) new={:#x} cur={:#x} zfunc={} d=({:#x},{:#x},{:#x})",
                                t.tex_addr,
                                px,
                                py,
                                z,
                                cur & zbuf_mask,
                                t.zfunc,
                                a.diffuse,
                                b.diffuse,
                                c.diffuse
                            );
                        }
                        continue;
                    }
                    (z, zaddr, cur)
                } else {
                    (0, 0, 0)
                };

                // Perspective-correct texture coordinate interpolation.
                let persp = t.tex_addr != 0 && (const_w != 0.0 || w_sum != 0.0);
                let (u, v) = if persp {
                    let inv_w = if const_w != 0.0 { const_w } else { 1.0 / w_sum };
                    (unum * inv_w, vnum * inv_w)
                } else {
                    (uaff, vaff)
                };

                // Source color and alpha through the stage-0 texture-stage
                // pipeline: the bound texel (or opaque white when unbound)
                // and the vertex colors feed the COLOROP/ALPHAOP operators.
                // D3DSHADE_FLAT uses the first vertex's colors for the whole
                // triangle, GOURAUD interpolates them.
                let diffuse = if t.flat_shade {
                    a.diffuse
                } else {
                    ((dfa as u32).min(255) << 24)
                        | ((dfr as u32).min(255) << 16)
                        | ((dfg as u32).min(255) << 8)
                        | (dfb as u32).min(255)
                };
                let specular = if t.uses_specular {
                    shade3(
                        t.flat_shade,
                        a.specular,
                        b.specular,
                        c.specular,
                        alpha,
                        beta,
                        gamma,
                    )
                } else {
                    0
                };
                let diff_a = ((diffuse >> 24) & 0xff) as f32;
                let texel = if t.tex_addr != 0 {
                    // rho is the texel-space UV derivative magnitude, needed
                    // both to pick the mip level and to choose between the
                    // magnification and minification filters. A uniform
                    // vertex w makes it a per-triangle constant (tri_tex).
                    let (taddr, tw, th, linear) = match tri_tex {
                        Some(sel) => sel,
                        None => {
                            let rho = if let Some((du, dv, duw, dvw, dw)) = uv_grad {
                                let (tw, th) = (t.tex_width as f32, t.tex_height as f32);
                                if persp {
                                    let iw = if const_w != 0.0 { const_w } else { 1.0 / w_sum };
                                    ((duw.0 - u * dw.0) * iw * tw)
                                        .abs()
                                        .max(((dvw.0 - v * dw.0) * iw * th).abs())
                                        .max(((duw.1 - u * dw.1) * iw * tw).abs())
                                        .max(((dvw.1 - v * dw.1) * iw * th).abs())
                                } else {
                                    (du.0 * tw)
                                        .abs()
                                        .max((dv.0 * th).abs())
                                        .max((du.1 * tw).abs())
                                        .max((dv.1 * th).abs())
                                }
                            } else {
                                0.0
                            };
                            mip_pick(t, base_level, rho)
                        }
                    };
                    if linear {
                        sample_texel_linear(m, taddr, tw, th, u, v, t.tex_fmt, t.addr_u, t.addr_v)
                    } else {
                        sample_texel(m, taddr, tw, th, u, v, t.tex_fmt, t.addr_u, t.addr_v)
                    }
                    .unwrap_or((0xff, 0, 0, 0xff))
                } else {
                    (0xff, 0xff, 0xff, 0xff)
                };
                let (r, g, bl, sa) = if t.tex_mod_diff {
                    // MODULATE(TEXTURE, DIFFUSE) on both pipes — four channel
                    // multiplies, no per-pixel arg/op decode.
                    (
                        (texel.0 as u32 * ((diffuse >> 16) & 0xff) / 255) as u8,
                        (texel.1 as u32 * ((diffuse >> 8) & 0xff) / 255) as u8,
                        (texel.2 as u32 * (diffuse & 0xff) / 255) as u8,
                        (texel.3 as u32 * ((diffuse >> 24) & 0xff) / 255) as f32,
                    )
                } else {
                    let arg1 = tss_resolve(t.color_arg1, texel, diffuse, specular, t.tfactor);
                    let arg2 = tss_resolve(t.color_arg2, texel, diffuse, specular, t.tfactor);
                    let (r, g, bl) = tss_color_op(t.color_op, arg1, arg2, texel.3, diff_a as u8);
                    let a1 = tss_resolve(t.alpha_arg1, texel, diffuse, specular, t.tfactor).3;
                    let a2 = tss_resolve(t.alpha_arg2, texel, diffuse, specular, t.tfactor).3;
                    (
                        r,
                        g,
                        bl,
                        tss_alpha_op(t.alpha_op, a1, a2, texel.3, diff_a as u8) as f32,
                    )
                };

                // Linear fog: view-space depth is 1/w (rhw).  Objects inside
                // FOGSTART keep full color, objects past FOGEND become fog.
                let mut rgb = (r, g, bl);
                if t.fog_linear && w_sum != 0.0 {
                    let f = fog_f.unwrap_or_else(|| {
                        ((t.fog_end - 1.0 / w_sum) / (t.fog_end - t.fog_start)).clamp(0.0, 1.0)
                    });
                    let mix = |c: u8, fc: u8| (c as f32 * f + fc as f32 * (1.0 - f)) as u8;
                    rgb = (
                        mix(rgb.0, t.fog_rgb.0),
                        mix(rgb.1, t.fog_rgb.1),
                        mix(rgb.2, t.fog_rgb.2),
                    );
                }
                // Dither rides the final 565 quantization when enabled.
                let color = if t.dither {
                    dither_565(rgb.0, rgb.1, rgb.2, px, py)
                } else {
                    pack_565(rgb.0, rgb.1, rgb.2)
                };

                // An alpha-tested-out fragment leaves color and depth alone.
                if t.alpha_test != 0 && !z_passes(t.alpha_func, sa as u32, t.alpha_ref) {
                    if let Some((x, y, w, h)) = probe
                        && !cmd.probe_hit.load(Ordering::Relaxed)
                        && !cmd.probe_miss.load(Ordering::Relaxed)
                        && (x..=x + w).contains(&px)
                        && (y..=y + h).contains(&py)
                    {
                        cmd.probe_miss.store(true, Ordering::Relaxed);
                        log::warn!(
                            "rasterize probe miss: alpha-test tex={:#x} px=({},{}) sa={} aref={} afunc={} d=({:#x},{:#x},{:#x})",
                            t.tex_addr,
                            px,
                            py,
                            sa as u32,
                            t.alpha_ref,
                            t.alpha_func,
                            a.diffuse,
                            b.diffuse,
                            c.diffuse,
                        );
                    }
                    continue;
                }

                // The depth test already ran up front; only the write is
                // deferred to here so an alpha-tested-out fragment leaves
                // the z-buffer alone (D3D's alpha-then-depth order). The
                // mask keeps non-depth bits (e.g. a D24S8 stencil byte).
                if z_in && t.zwrite != 0 {
                    depth_write(m, zaddr, t.zbuf_bpp, (zcur & !zbuf_mask) | z);
                }

                let pixel_addr = rtrow + px as u32 * 2;
                let color = if t.alpha_blend != 0 {
                    let dst = depth_read(m, pixel_addr, 2) as u16;
                    blend_565(dst, color, sa, t.src_blend, t.dst_blend)
                } else {
                    color
                };
                depth_write(m, pixel_addr, 2, color as u32);
                written += 1;
                last = color as u32;
                if let Some((x, y, w, h)) = probe
                    && !cmd.probe_hit.load(Ordering::Relaxed)
                    && (x..=x + w).contains(&px)
                    && (y..=y + h).contains(&py)
                {
                    cmd.probe_hit.store(true, Ordering::Relaxed);
                    log::warn!(
                        "rasterize probe: prim={} fvf={:#x} rt={:#x} tex={:#x} fmt={} {}x{} mips={} color={color:#06x} sa={} zen={} zw={} zf={} atest={} afunc={} aref={} blend={} sb={} db={} a=({},{},z={} d={:#x} uv={},{}) b=({},{},z={} d={:#x} uv={},{}) c=({},{},z={} d={:#x} uv={},{})",
                        cmd.prim,
                        cmd.fvf,
                        t.rt_addr,
                        t.tex_addr,
                        t.tex_fmt,
                        t.tex_width,
                        t.tex_height,
                        t.tex_mips.len(),
                        sa as u32,
                        t.zenable,
                        t.zwrite,
                        t.zfunc,
                        t.alpha_test,
                        t.alpha_func,
                        t.alpha_ref,
                        t.alpha_blend,
                        t.src_blend,
                        t.dst_blend,
                        a.x,
                        a.y,
                        a.z,
                        a.diffuse,
                        a.u,
                        a.v,
                        b.x,
                        b.y,
                        b.z,
                        b.diffuse,
                        b.u,
                        b.v,
                        c.x,
                        c.y,
                        c.z,
                        c.diffuse,
                        c.u,
                        c.v,
                    );
                    // Dump each distinct texture feeding the probed draws.
                    if t.tex_addr != 0 {
                        static DUMPED: std::sync::Mutex<Option<std::collections::HashSet<u32>>> =
                            std::sync::Mutex::new(None);
                        if DUMPED
                            .lock()
                            .unwrap()
                            .get_or_insert_with(Default::default)
                            .insert(t.tex_addr)
                        {
                            let (ta, tw, th) = base_level;
                            let mut out = format!("P6\n{tw} {th}\n255\n").into_bytes();
                            for i in 0..(tw * th) {
                                let p = m.rd16(ta + i * 2).unwrap_or(0);
                                let (r, g, b, _a) = decode_texel(p, t.tex_fmt);
                                out.push(r);
                                out.push(g);
                                out.push(b);
                            }
                            let path = format!("/tmp/probe_tex_{ta:08x}.ppm");
                            let _ = std::fs::write(&path, out);
                            log::warn!("probe tex dump: addr={ta:#x} {tw}x{th} -> {path}");
                        }
                    }
                }
            }
        }
        if prof {
            SCALAR_PX.fetch_add((written - w_base) as u64, Ordering::Relaxed);
        }
    }
    // Lines draw as one-pixel spans: walk each segment at pixel granularity
    // with the same shading pipeline the triangle path applies.
    let xmax = t.rt_width.saturating_sub(1) as f32;
    let ymax = t.rt_height.saturating_sub(1) as f32;
    for &[a, b] in &cmd.seg_verts {
        let clipped = clip_segment_t(a.x, a.y, b.x, b.y, xmax, ymax);
        if ENV_KNOBS.line_debug {
            log::debug!(
                "line seg: ({},{},z={} w={} d={:#x}) -> ({},{},z={} w={} d={:#x}) clip={:?} zen={} zw={} zf={} zbuf={:#x} atest={} afunc={} aref={} blend={} sb={} db={}",
                a.x,
                a.y,
                a.z,
                a.w,
                a.diffuse,
                b.x,
                b.y,
                b.z,
                b.w,
                b.diffuse,
                clipped,
                t.zenable,
                t.zwrite,
                t.zfunc,
                zbuf_addr,
                t.alpha_test,
                t.alpha_func,
                t.alpha_ref,
                t.alpha_blend,
                t.src_blend,
                t.dst_blend,
            );
        }
        let Some((t0, t1)) = clipped else {
            continue;
        };
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let span = ((dx * (t1 - t0)).abs()).max((dy * (t1 - t0)).abs());
        if !span.is_finite() {
            continue;
        }
        // One sample per pixel along the longer axis; the cap keeps a
        // degenerate coordinate from turning into an unbounded loop.
        let steps = (span.ceil() as i64).clamp(0, 1 << 16);
        let inv_steps = if steps == 0 { 0.0 } else { 1.0 / steps as f32 };
        for i in 0..=steps {
            let ti = if steps == 0 {
                t0
            } else {
                t0 + (t1 - t0) * (i as f32 * inv_steps)
            };
            let px = (a.x + dx * ti).round() as i32;
            let py = (a.y + dy * ti).round() as i32;
            if !(0..t.rt_width as i32).contains(&px)
                || !(0..t.rt_height as i32).contains(&py)
                || (slot >= 0 && (py & (PLAN_MOD as i32 - 1)) != slot)
            {
                continue;
            }
            let one = 1.0 - ti;
            let w_sum = one * a.w + ti * b.w;
            let persp = t.tex_addr != 0 && w_sum != 0.0;
            let u = if persp {
                (one * a.u_w + ti * b.u_w) / w_sum
            } else {
                one * a.u + ti * b.u
            };
            let v = if persp {
                (one * a.v_w + ti * b.v_w) / w_sum
            } else {
                one * a.v + ti * b.v
            };

            let diffuse = shade2(t.flat_shade, a.diffuse, b.diffuse, one, ti);
            let specular = if t.uses_specular {
                shade2(t.flat_shade, a.specular, b.specular, one, ti)
            } else {
                0
            };
            let diff_a = ((diffuse >> 24) & 0xff) as f32;
            let texel = if t.tex_addr != 0 {
                // A one-pixel line has no cross direction for a mip
                // derivative, so it samples the base level; the configured
                // magnification filter picks nearest vs linear.
                let (taddr, tw, th) = (t.tex_addr, t.tex_width, t.tex_height);
                if t.mag_filter == 2 {
                    sample_texel_linear(m, taddr, tw, th, u, v, t.tex_fmt, t.addr_u, t.addr_v)
                } else {
                    sample_texel(m, taddr, tw, th, u, v, t.tex_fmt, t.addr_u, t.addr_v)
                }
                .unwrap_or((0xff, 0, 0, 0xff))
            } else {
                (0xff, 0xff, 0xff, 0xff)
            };
            let (r, g, bl, sa) = if t.tex_mod_diff {
                (
                    (texel.0 as u32 * ((diffuse >> 16) & 0xff) / 255) as u8,
                    (texel.1 as u32 * ((diffuse >> 8) & 0xff) / 255) as u8,
                    (texel.2 as u32 * (diffuse & 0xff) / 255) as u8,
                    (texel.3 as u32 * ((diffuse >> 24) & 0xff) / 255) as f32,
                )
            } else {
                let arg1 = tss_resolve(t.color_arg1, texel, diffuse, specular, t.tfactor);
                let arg2 = tss_resolve(t.color_arg2, texel, diffuse, specular, t.tfactor);
                let (r, g, bl) = tss_color_op(t.color_op, arg1, arg2, texel.3, diff_a as u8);
                let a1 = tss_resolve(t.alpha_arg1, texel, diffuse, specular, t.tfactor).3;
                let a2 = tss_resolve(t.alpha_arg2, texel, diffuse, specular, t.tfactor).3;
                (
                    r,
                    g,
                    bl,
                    tss_alpha_op(t.alpha_op, a1, a2, texel.3, diff_a as u8) as f32,
                )
            };

            let mut rgb = (r, g, bl);
            if t.fog_linear && w_sum != 0.0 {
                let dist = 1.0 / w_sum;
                let f = ((t.fog_end - dist) / (t.fog_end - t.fog_start)).clamp(0.0, 1.0);
                let mix = |c: u8, fc: u8| (c as f32 * f + fc as f32 * (1.0 - f)) as u8;
                rgb = (
                    mix(rgb.0, t.fog_rgb.0),
                    mix(rgb.1, t.fog_rgb.1),
                    mix(rgb.2, t.fog_rgb.2),
                );
            }
            let color = if t.dither {
                dither_565(rgb.0, rgb.1, rgb.2, px, py)
            } else {
                pack_565(rgb.0, rgb.1, rgb.2)
            };

            if t.alpha_test != 0 && !z_passes(t.alpha_func, sa as u32, t.alpha_ref) {
                continue;
            }

            if zbuf_addr != 0 && (px as u32) < t.zbuf_width && (py as u32) < t.zbuf_height {
                let z = depth_to_field(one * a.z + ti * b.z, zbuf_mask);
                let zaddr = zbuf_addr + py as u32 * zstride + px as u32 * t.zbuf_bpp;
                let cur = depth_read(m, zaddr, t.zbuf_bpp);
                if !z_passes(t.zfunc, z, cur & zbuf_mask) {
                    continue;
                }
                if t.zwrite != 0 {
                    depth_write(m, zaddr, t.zbuf_bpp, (cur & !zbuf_mask) | z);
                }
            }

            let pixel_addr = t.rt_addr + py as u32 * stride + px as u32 * 2;
            let color = if t.alpha_blend != 0 {
                let dst = depth_read(m, pixel_addr, 2) as u16;
                blend_565(dst, color, sa, t.src_blend, t.dst_blend)
            } else {
                color
            };
            depth_write(m, pixel_addr, 2, color as u32);
            written += 1;
            last = color as u32;
        }
    }
    if written != 0 {
        cmd.pixels_written.fetch_add(written, Ordering::Relaxed);
        cmd.last_color.store(last, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_desc7_has_the_win32_layout_size() {
        assert_eq!(std::mem::size_of::<D3DDEVICEDESC7>(), 236);
        assert_eq!(std::mem::size_of::<D3DPRIMCAPS>(), 56);
        assert_eq!(std::mem::size_of::<D3DVERTEXBUFFERDESC>(), 16);
        assert_eq!(std::mem::size_of::<D3DVIEWPORT7>(), 24);
        assert_eq!(std::mem::size_of::<D3DMATERIAL7>(), 68);
        assert_eq!(std::mem::size_of::<D3DCLIPSTATUS>(), 32);
    }

    #[test]
    fn clip_segment_t_bounds_the_visible_range() {
        // Fully inside horizontal segment keeps the whole range.
        assert_eq!(
            clip_segment_t(1.0, 5.0, 9.0, 5.0, 19.0, 19.0),
            Some((0.0, 1.0))
        );
        // Entering from the left clips t0 to where x reaches the left edge.
        assert_eq!(
            clip_segment_t(-10.0, 5.0, 10.0, 5.0, 19.0, 19.0),
            Some((0.5, 1.0))
        );
        // Exiting past the right edge clips t1.
        assert_eq!(
            clip_segment_t(10.0, 5.0, 30.0, 5.0, 19.0, 19.0),
            Some((0.0, 0.45))
        );
        // Entirely outside on one side is rejected.
        assert_eq!(clip_segment_t(-5.0, 1.0, -1.0, 1.0, 19.0, 19.0), None);
        // A segment parallel to an edge but outside it is rejected.
        assert_eq!(clip_segment_t(1.0, -3.0, 9.0, -3.0, 19.0, 19.0), None);
        // Diagonal crossing two edges clips both ends.
        assert_eq!(
            clip_segment_t(-10.0, -10.0, 30.0, 30.0, 19.0, 19.0),
            Some((0.25, 0.725))
        );
    }

    #[test]
    fn clear_regions_scope_to_the_viewport() {
        // No rect list clears the whole viewport; no viewport means the
        // whole surface (the sentinel is clamped by the fill path).
        let vp = Some((32i32, 55i32, 639i32, 247i32));
        assert_eq!(clear_regions(&[], vp), vec![(32, 55, 639, 247)]);
        assert_eq!(clear_regions(&[], None), vec![(0, 0, i32::MAX, i32::MAX)]);
        // Explicit rects are intersected with the viewport.
        let rects = [(0, 0, 640, 480), (600, 300, 640, 480)];
        assert_eq!(
            clear_regions(&rects, Some((499, 360, 623, 470))),
            vec![(499, 360, 623, 470), (600, 360, 623, 470)]
        );
        // Rects fully outside the viewport clear nothing at all.
        assert!(clear_regions(&[(0, 0, 100, 100)], Some((499, 360, 623, 470))).is_empty());
        // Without a viewport, explicit rects pass through untouched.
        assert_eq!(clear_regions(&rects, None), rects.to_vec());
    }

    #[test]
    fn depth_field_packs_into_the_declared_mask() {
        // 16-bit and 32-bit full-width depth.
        assert_eq!(depth_to_field(1.0, 0xFFFF), 0xFFFF);
        assert_eq!(depth_to_field(0.0, 0xFFFF), 0);
        assert_eq!(depth_to_field(0.5, 0xFFFF), 32767);
        assert_eq!(depth_to_field(1.0, 0xFFFF_FFFF), 0xFFFF_FFFF);
        // D24S8: depth lives in the high 24 bits; the stencil byte stays 0.
        assert_eq!(depth_to_field(1.0, 0xFFFF_FF00), 0xFFFF_FF00);
        assert_eq!(depth_to_field(0.5, 0xFFFF_FF00), 0x7FFF_FF00);
        // Out-of-range clamps into the field.
        assert_eq!(depth_to_field(2.0, 0xFFFF), 0xFFFF);
        assert_eq!(depth_to_field(-1.0, 0xFFFF), 0);
    }

    #[test]
    fn depth_elements_read_and_write_their_own_width() {
        let memory = Memory::leak_new(0x1000);
        let m = PixMem::new(&memory.bytes[..]);
        depth_write(m, 0x100, 2, 0xABCD);
        assert_eq!(depth_read(m, 0x100, 2), 0xABCD);
        assert_eq!(memory.read::<u8>(0x102), 0); // byte past the element untouched
        depth_write(m, 0x104, 4, 0xDEAD_BEEF);
        assert_eq!(depth_read(m, 0x104, 4), 0xDEAD_BEEF);
        depth_write(m, 0x108, 3, 0x12_3456);
        assert_eq!(depth_read(m, 0x108, 3), 0x12_3456);
        assert_eq!(memory.read::<u8>(0x10B), 0);
    }

    #[test]
    fn point_sampling_reaches_every_texel() {
        // A 2x1 texture: u*(width-1) could never select the right texel.
        let mut memory = Memory::leak_new(0x1000);
        memory.write::<u16>(0x100, pack_565(255, 0, 0));
        memory.write::<u16>(0x102, pack_565(0, 0, 255));
        let sample = |u: f32| {
            sample_texel(
                PixMem::new(&memory.bytes[..]),
                0x100,
                2,
                1,
                u,
                0.0,
                TEXFMT_RGB565,
                1,
                1,
            )
            .unwrap()
        };
        assert_eq!(sample(0.25).0, 255);
        assert_eq!(sample(0.5).2, 255);
        assert_eq!(sample(0.75).2, 255);
        // Wrap: u just below 1 selects the last texel, u = 1 wraps to first.
        let mut memory = Memory::leak_new(0x1000);
        for i in 0..4u32 {
            memory.write::<u16>(0x100 + i * 2, pack_565((i * 60) as u8, 0, 0));
        }
        let sample4 = |u: f32| {
            let (r, g, b, _a) = sample_texel(
                PixMem::new(&memory.bytes[..]),
                0x100,
                4,
                1,
                u,
                0.0,
                TEXFMT_RGB565,
                1,
                1,
            )
            .unwrap();
            pack_565(r, g, b)
        };
        assert_eq!(sample4(0.9), pack_565(180, 0, 0));
        assert_eq!(sample4(1.0), pack_565(0, 0, 0));
    }

    #[test]
    fn vertex_size_computes_fvf_strides() {
        // D3DFVF_XYZ | D3DFVF_NORMAL | D3DFVF_DIFFUSE | D3DFVF_TEX1
        assert_eq!(vertex_size(0x002 | 0x010 | 0x040 | 0x100), 12 + 12 + 4 + 8);
        // D3DFVF_XYZRHW | D3DFVF_DIFFUSE | D3DFVF_TEX2
        assert_eq!(vertex_size(0x004 | 0x040 | 0x200), 16 + 4 + 16);
        // D3DFVF_XYZB3 (3 blend weights)
        assert_eq!(vertex_size(0x00a), 12 + 3 * 4);
    }

    #[test]
    fn d3d7_object_lifetime_addref_release() {
        // IDirect3D7::QueryInterface/AddRef/Release now track a real ref
        // count and free the object on the last release.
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

        let mut ctx = context();
        d3d_state().d3d7_objects.borrow_mut().clear();
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x10000);
        }
        unsafe {
            IDirect3D7::VTABLE = 0x1234;
        }

        let mut k32 = crate::kernel32::lock();
        let d3d = IDirect3D7::new(&mut ctx, &mut k32.process_heap).unwrap();
        drop(k32);
        assert_eq!(d3d_state().d3d7_objects.borrow()[&d3d], 1);

        // QI for the same IID AddRefs the returned pointer.
        const RIID: u32 = 0x2000;
        const PPV: u32 = 0x3000;
        ctx.memory.write(RIID, IID_IDirect3D7);
        assert_eq!(
            IDirect3D7::QueryInterface(&mut ctx, d3d, RIID, PPV),
            crate::ddraw::DD::OK
        );
        assert_eq!(ctx.memory.try_read::<u32>(PPV), Some(d3d));
        assert_eq!(d3d_state().d3d7_objects.borrow()[&d3d], 2);

        // Unsupported IID leaves the ref count unchanged.
        ctx.memory.write(
            RIID + 0x20,
            crate::ddraw::GUID::new(0xdead_beef, 0xcafe, 0xbabe, [1, 2, 3, 4, 5, 6, 7, 8]),
        );
        ctx.memory.write::<u32>(PPV + 0x20, 0x42);
        assert_eq!(
            IDirect3D7::QueryInterface(&mut ctx, d3d, RIID + 0x20, PPV + 0x20),
            crate::ddraw::DD::E_NOINTERFACE
        );
        assert_eq!(ctx.memory.try_read::<u32>(PPV + 0x20), Some(0));
        assert_eq!(d3d_state().d3d7_objects.borrow()[&d3d], 2);

        // AddRef/Release round-trip to zero frees the object.
        assert_eq!(IDirect3D7::AddRef(&mut ctx, d3d), 3);
        assert_eq!(IDirect3D7::Release(&mut ctx, d3d), 2);
        assert_eq!(IDirect3D7::Release(&mut ctx, d3d), 1);
        assert_eq!(IDirect3D7::Release(&mut ctx, d3d), 0);
        assert!(!d3d_state().d3d7_objects.borrow().contains_key(&d3d));

        // Releasing an unknown or already-freed pointer is a no-op.
        assert_eq!(IDirect3D7::Release(&mut ctx, d3d), 0);
    }

    #[test]
    fn d3d7_device_lifetime_addref_release() {
        // IDirect3DDevice7::QueryInterface/AddRef/Release now track a real
        // ref count and free the object on the last release.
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

        let mut ctx = context();
        d3d_state().devices.borrow_mut().clear();
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x10000);
        }

        let k32 = crate::kernel32::lock();
        let addr = k32.process_heap.try_alloc(&mut ctx.memory, 4).unwrap();
        ctx.memory.write::<u32>(addr, 0x1234);
        d3d_state()
            .devices
            .borrow_mut()
            .insert(addr, Device::new(addr, 0, 0));
        drop(k32);
        assert_eq!(d3d_state().devices.borrow()[&addr].refs, 1);

        const RIID: u32 = 0x2000;
        const PPV: u32 = 0x3000;
        ctx.memory
            .write(RIID, crate::ddraw::GUID::new(0, 0, 0, [0; 8]));
        assert_eq!(
            IDirect3DDevice7::QueryInterface(&mut ctx, addr, RIID, PPV),
            crate::ddraw::DD::OK
        );
        assert_eq!(ctx.memory.try_read::<u32>(PPV), Some(addr));
        assert_eq!(d3d_state().devices.borrow()[&addr].refs, 2);

        // An unsupported interface leaves the ref count unchanged.
        ctx.memory.write(
            RIID + 0x20,
            crate::ddraw::GUID::new(0xdead_beef, 0xcafe, 0xbabe, [1, 2, 3, 4, 5, 6, 7, 8]),
        );
        assert_eq!(
            IDirect3DDevice7::QueryInterface(&mut ctx, addr, RIID + 0x20, PPV + 0x20),
            crate::ddraw::DD::E_NOINTERFACE
        );
        assert_eq!(d3d_state().devices.borrow()[&addr].refs, 2);

        // AddRef/Release round-trip to zero frees the object.
        assert_eq!(IDirect3DDevice7::AddRef(&mut ctx, addr), 3);
        assert_eq!(IDirect3DDevice7::Release(&mut ctx, addr), 2);
        assert_eq!(IDirect3DDevice7::Release(&mut ctx, addr), 1);
        assert_eq!(IDirect3DDevice7::Release(&mut ctx, addr), 0);
        assert!(!d3d_state().devices.borrow().contains_key(&addr));

        // Releasing an unknown pointer is a no-op.
        assert_eq!(IDirect3DDevice7::Release(&mut ctx, addr), 0);
    }

    #[test]
    fn device_getters_addref_returned_interfaces() {
        // GetDirect3D, GetRenderTarget, and GetTexture return interface
        // pointers that are AddRefed, matching the COM contract.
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

        let mut ctx = context();
        const D3D: u32 = 0x5000;
        const DEV: u32 = 0x6000;
        const SURF: u32 = 0x7000;
        const SURF2: u32 = 0x7100;
        const PPV: u32 = 0x3000;

        // One reference for the caller, one for the device's hold — as
        // CreateDevice leaves it.
        d3d_state().d3d7_objects.borrow_mut().insert(D3D, 2);
        d3d_state()
            .devices
            .borrow_mut()
            .insert(DEV, Device::new(DEV, D3D, 0));

        let window = std::rc::Rc::new(RefCell::new(crate::user32::Window {
            hwnd: crate::user32::HWND::from_raw(1),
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
            host: unsafe { std::mem::zeroed() },
            pixels: None,
            surface: None,
        }));
        for addr in [SURF, SURF2] {
            bump_rast_epoch();
            state().surf.borrow_mut().insert(
                addr,
                std::rc::Rc::new(RefCell::new(crate::ddraw::Surface {
                    addr,
                    refs: 1,
                    width: 2,
                    height: 2,
                    bytes_per_pixel: 2,
                    target: crate::ddraw::Target::Window(window.clone()),
                    primary: None,
                    attached: None,
                    attachments: Vec::new(),
                    pixels: None,
                    palette: None,
                    clipper: None,
                    src_color_key: None,
                    dst_color_key: None,
                    caps: Default::default(),
                    pixel_format: DDPIXELFORMAT::default(),
                    private_data: Default::default(),
                    uniqueness: 1,
                    priority: 0,
                    max_lod: 0,
                    rgba_scratch: Vec::new(),
                    present_scratch: Vec::new(),
                })),
            );
        }

        // SetTexture/SetRenderTarget take a reference on the binding.
        assert_eq!(
            IDirect3DDevice7::SetTexture(&mut ctx, DEV, 0, SURF),
            crate::ddraw::DD::OK
        );
        assert_eq!(state().surf.borrow()[&SURF].borrow().refs, 2);
        assert_eq!(
            IDirect3DDevice7::SetRenderTarget(&mut ctx, DEV, SURF2, 0),
            crate::ddraw::DD::OK
        );
        assert_eq!(state().surf.borrow()[&SURF2].borrow().refs, 2);

        // The getters AddRef what they return.
        assert_eq!(
            IDirect3DDevice7::GetDirect3D(&mut ctx, DEV, PPV),
            crate::ddraw::DD::OK
        );
        assert_eq!(ctx.memory.read::<u32>(PPV), D3D);
        assert_eq!(d3d_state().d3d7_objects.borrow()[&D3D], 3);
        assert_eq!(
            IDirect3DDevice7::GetRenderTarget(&mut ctx, DEV, PPV),
            crate::ddraw::DD::OK
        );
        assert_eq!(ctx.memory.read::<u32>(PPV), SURF2);
        assert_eq!(state().surf.borrow()[&SURF2].borrow().refs, 3);
        assert_eq!(
            IDirect3DDevice7::GetTexture(&mut ctx, DEV, 0, PPV),
            crate::ddraw::DD::OK
        );
        assert_eq!(ctx.memory.read::<u32>(PPV), SURF);
        assert_eq!(state().surf.borrow()[&SURF].borrow().refs, 3);

        // Rebinding releases the replaced reference.
        assert_eq!(
            IDirect3DDevice7::SetTexture(&mut ctx, DEV, 0, SURF2),
            crate::ddraw::DD::OK
        );
        assert_eq!(state().surf.borrow()[&SURF].borrow().refs, 2);
        assert_eq!(state().surf.borrow()[&SURF2].borrow().refs, 4);
        assert_eq!(
            IDirect3DDevice7::SetTexture(&mut ctx, DEV, 0, 0),
            crate::ddraw::DD::OK
        );
        assert_eq!(state().surf.borrow()[&SURF2].borrow().refs, 3);

        // The last device Release drops the texture, render-target, and
        // Direct3D references it held.
        assert_eq!(IDirect3DDevice7::Release(&mut ctx, DEV), 0);
        assert!(!d3d_state().devices.borrow().contains_key(&DEV));
        assert_eq!(state().surf.borrow()[&SURF].borrow().refs, 2);
        assert_eq!(state().surf.borrow()[&SURF2].borrow().refs, 2);
        assert_eq!(d3d_state().d3d7_objects.borrow()[&D3D], 2);

        state().surf.borrow_mut().clear();
        bump_rast_epoch();
        d3d_state().d3d7_objects.borrow_mut().clear();
    }

    #[test]
    fn d3d7_vertex_buffer_lifetime_addref_release() {
        // IDirect3DVertexBuffer7::QueryInterface/AddRef/Release now track a
        // real ref count and free the vertex buffer data on the last release.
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

        let mut ctx = context();
        d3d_state().vertex_buffers.borrow_mut().clear();
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x10000);
        }
        unsafe {
            IDirect3DVertexBuffer7::VTABLE = 0x1234;
        }

        const DESC: u32 = 0x1000;
        const PPV: u32 = 0x2000;
        ctx.memory.write(
            DESC,
            D3DVERTEXBUFFERDESC {
                dwSize: std::mem::size_of::<D3DVERTEXBUFFERDESC>() as u32,
                dwCaps: 0,
                dwFVF: 0,
                dwNumVertices: 1,
            },
        );
        assert_eq!(
            IDirect3D7::CreateVertexBuffer(&mut ctx, 0, DESC, PPV, 0),
            crate::ddraw::DD::OK
        );
        let vb = ctx.memory.read::<u32>(PPV);
        assert_ne!(vb, 0);
        assert_eq!(d3d_state().vertex_buffers.borrow()[&vb].refs, 1);

        const RIID: u32 = 0x3000;
        const QI_PPV: u32 = 0x4000;
        ctx.memory
            .write(RIID, crate::ddraw::GUID::new(0, 0, 0, [0; 8]));
        assert_eq!(
            IDirect3DVertexBuffer7::QueryInterface(&mut ctx, vb, RIID, QI_PPV),
            crate::ddraw::DD::OK
        );
        assert_eq!(ctx.memory.try_read::<u32>(QI_PPV), Some(vb));
        assert_eq!(d3d_state().vertex_buffers.borrow()[&vb].refs, 2);

        // AddRef/Release round-trip to zero frees the object and its data.
        assert_eq!(IDirect3DVertexBuffer7::AddRef(&mut ctx, vb), 3);
        assert_eq!(IDirect3DVertexBuffer7::Release(&mut ctx, vb), 2);
        assert_eq!(IDirect3DVertexBuffer7::Release(&mut ctx, vb), 1);
        assert_eq!(IDirect3DVertexBuffer7::Release(&mut ctx, vb), 0);
        assert!(!d3d_state().vertex_buffers.borrow().contains_key(&vb));

        // Releasing an unknown pointer is a no-op.
        assert_eq!(IDirect3DVertexBuffer7::Release(&mut ctx, vb), 0);
    }

    #[test]
    fn tss_operators_match_the_d3d7_texture_stage_semantics() {
        let texel = (200, 100, 50, 255);
        let diffuse = 0x80_80_40_20u32; // a=0x80 r=0x80 g=0x40 b=0x20
        let specular = 0xff_00_00_00u32;
        let arg = |a| tss_resolve(a, texel, diffuse, specular, 0xffff_ffff);

        // D3DTA_* sources.
        assert_eq!(arg(0), (0x80, 0x40, 0x20, 0x80)); // DIFFUSE
        assert_eq!(arg(1), (0x80, 0x40, 0x20, 0x80)); // CURRENT == diffuse here
        assert_eq!(arg(2), texel); // TEXTURE
        assert_eq!(arg(3), (0xff, 0xff, 0xff, 0xff)); // TFACTOR
        assert_eq!(arg(4), (0x00, 0x00, 0x00, 0xff)); // SPECULAR
        // COMPLEMENT inverts, ALPHAREPLICATE broadcasts alpha to color.
        assert_eq!(arg(2 | 0x10), (55, 155, 205, 0));
        assert_eq!(arg(0x20).0, 0x80);

        // The ops the game actually sets: MODULATE(tex, diffuse).
        let (r, g, b) = tss_color_op(4, arg(2), arg(0), texel.3, 0x80);
        assert_eq!((r, g, b), (100u8, 25u8, 6u8));
        // SELECTARG1 passes the texture through; DISABLE/SELECTARG2 keep diffuse.
        assert_eq!(
            tss_color_op(2, arg(2), arg(0), 255, 255),
            (texel.0, texel.1, texel.2)
        );
        assert_eq!(
            tss_color_op(1, arg(2), arg(0), 255, 255),
            (0x80, 0x40, 0x20)
        );
        // MODULATE2X doubles and clamps.
        assert_eq!(
            tss_color_op(5, (200, 200, 200, 0), (200, 200, 200, 0), 255, 255).0,
            255
        );
        // BLENDDIFFUSEALPHA lerps by the diffuse alpha (0x80/255).
        let (r, _g, _b) = tss_color_op(12, (255, 0, 0, 0), (0, 0, 255, 0), 255, 0x80);
        assert_eq!(r, 128);

        // Alpha pipe: MODULATE multiplies, SELECTARG1 passes texture alpha.
        assert_eq!(tss_alpha_op(4, 200, 0x80, 0, 0), 100);
        assert_eq!(tss_alpha_op(2, 200, 0x80, 0, 0), 200);
    }

    #[test]
    fn texture_address_modes_map_out_of_range_indices() {
        // WRAP repeats; CLAMP pins to the edge; MIRROR flips odd periods.
        assert_eq!(addr_index(-1, 4, 1), 3);
        assert_eq!(addr_index(5, 4, 1), 1);
        assert_eq!(addr_index(-3, 4, 3), 0);
        assert_eq!(addr_index(9, 4, 3), 3);
        assert_eq!(addr_index(4, 4, 2), 3); // seam of the mirrored period
        assert_eq!(addr_index(5, 4, 2), 3);
        assert_eq!(addr_index(7, 4, 2), 1);
        assert_eq!(addr_index(-1, 4, 2), 1);
        // Unsupported modes fall back to WRAP.
        assert_eq!(addr_index(-1, 4, 4), 3);
    }

    #[test]
    fn dither_and_texture_transform_cover_their_states() {
        // dither_565 nudges a channel by up to half a step: 131 sits 5
        // below the next 5-bit boundary, so a mid Bayer threshold lifts
        // it over while a zero threshold does not.
        let at = |x, y| dither_565(131, 131, 131, x, y);
        assert_eq!(at(0, 0), pack_565(131, 131, 131));
        assert!(at(3, 0) > pack_565(131, 131, 131));
        // A translate matrix shifts the texture coordinates.
        let mut m = [0.0f32; 16];
        m[0] = 1.0;
        m[5] = 1.0;
        m[10] = 1.0;
        m[15] = 1.0;
        m[12] = 0.25;
        m[13] = -0.5;
        let mut v = RhwVertex {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 2.0,
            diffuse: 0,
            specular: 0,
            u: 1.0,
            v: 1.0,
            u_w: 2.0,
            v_w: 2.0,
        };
        transform_texcoords(&mut v, &m);
        assert_eq!((v.u, v.v), (1.25, 0.5));
        assert_eq!((v.u_w, v.v_w), (2.5, 1.0));
    }

    #[test]
    fn transform_path_projects_and_divides_through_the_viewport() {
        let mut memory = Memory::leak_new(0x1000);
        // FVF 0x1e2 = XYZ|PSIZE|DIFFUSE|SPECULAR|TEX1, stride 32.
        memory.write::<f32>(0x100, 4.0); // x
        memory.write::<f32>(0x104, 2.0); // y
        memory.write::<f32>(0x108, 0.0); // z
        memory.write::<u32>(0x110, 0x11223344); // diffuse (psize at 0x10c)
        memory.write::<f32>(0x118, 0.5); // u
        memory.write::<f32>(0x11c, 0.25); // v
        // Perspective-ish mvp: x_clip = x/4, y_clip = y/2, w_clip = 2.
        let mut mvp = [0.0f32; 16];
        mvp[0] = 0.25;
        mvp[5] = 0.5;
        mvp[10] = 1.0;
        mvp[15] = 2.0;
        let vp = (10.0, 20.0, 200.0, 100.0, 0.0, 1.0, true);
        let cv = read_clip_vertex(
            VRec::new(&memory, 0x100, 44),
            0x1e2,
            &mvp,
            fvf_offsets(0x1e2),
        );
        let v = project_clip(&cv, &vp).unwrap();
        // x_ndc = (4*0.25)/2 = 0.5 -> sx = 10 + 1.5*100 = 160
        // y_ndc = (2*0.5)/2 = 0.5 -> sy = 20 + 0.5*50 = 45
        assert_eq!((v.x, v.y), (160.0, 45.0));
        assert_eq!(v.w, 0.5);
        assert_eq!(v.diffuse, 0x11223344);
        assert_eq!((v.u_w, v.v_w), (0.25, 0.125));
        // w <= 0 fails projection.
        let mut back = mvp;
        back[15] = -1.0;
        let cb = read_clip_vertex(
            VRec::new(&memory, 0x100, 44),
            0x1e2,
            &back,
            fvf_offsets(0x1e2),
        );
        assert!(project_clip(&cb, &vp).is_none());
    }

    #[test]
    fn clip_poly_near_keeps_the_front_part_of_a_straddling_triangle() {
        let mk = |cx: f32, cz: f32, cw: f32| ClipVertex {
            cx,
            cy: 0.0,
            cz,
            cw,
            diffuse: 0xffff_ffff,
            specular: 0,
            u: 0.5,
            v: 0.5,
        };
        // Two vertices in front (w>0, z>0), one behind the near plane.
        let poly = clip_poly_near(&[mk(0.0, 1.0, 2.0), mk(1.0, 1.0, 2.0), mk(0.5, -2.0, 2.0)]);
        assert!(poly.len() >= 3);
        assert!(poly.iter().all(|v| v.cw >= 1e-6 && v.cz >= 0.0));
        let vp = (0.0, 0.0, 640.0, 480.0, 0.0, 1.0, true);
        assert!(poly.iter().all(|v| project_clip(v, &vp).is_some()));
        // Fully behind: nothing survives.
        assert!(
            clip_poly_near(&[mk(0.0, -1.0, 2.0), mk(1.0, -1.0, 2.0), mk(0.5, -1.0, 2.0)])
                .is_empty()
        );
        // Behind the eye (w<0): nothing survives either.
        assert!(
            clip_poly_near(&[mk(0.0, 1.0, -2.0), mk(1.0, 1.0, -2.0), mk(0.5, 1.0, -2.0)])
                .is_empty()
        );
    }

    #[test]
    fn clip_seg_near_clips_a_straddling_segment() {
        let mk = |cx: f32, cz: f32, cw: f32| ClipVertex {
            cx,
            cy: 0.0,
            cz,
            cw,
            diffuse: 0xffff_ffff,
            specular: 0,
            u: 0.0,
            v: 0.0,
        };
        let front = mk(0.0, 1.0, 2.0);
        let back = mk(2.0, -1.0, 2.0);
        let (a, b) = clip_seg_near(&front, &back).unwrap();
        assert_eq!(a.cz, 1.0);
        assert!(b.cz.abs() < 1e-6);
        // Both endpoints out: nothing.
        assert!(clip_seg_near(&mk(0.0, -1.0, 2.0), &mk(1.0, -1.0, 2.0)).is_none());
    }

    #[test]
    fn world_transform_slot_aliases_d3d6_and_d3d7_ids() {
        // D3D6 D3DTRANSFORMSTATE_WORLD(1) and D3D7 D3DTS_WORLDMATRIX(0)
        // (256) are one slot: the last write wins regardless of which id
        // names it, and either id reads the shared entry back.
        let mut ctx = Context {
            cpu: CPU::default(),
            thread_handle: 0,
            thread_id: 0,
            memory: Memory::leak_new(0x20_000),
            blocks: &[],
            cache: BlockCache::default(),
        };
        d3d_state().devices.borrow_mut().clear();
        d3d_state()
            .devices
            .borrow_mut()
            .insert(0x5000, Device::new(0x5000, 0x100, 0x200));

        let mut m = [0.0f32; 16];
        m[0] = 1.0;
        m[5] = 1.0;
        m[10] = 1.0;
        m[15] = 1.0;
        m[12] = 7.0;
        ctx.memory.write(0x1000u32, m);
        IDirect3DDevice7::SetTransform(&mut ctx, 0x5000, 1, 0x1000);
        IDirect3DDevice7::GetTransform(&mut ctx, 0x5000, 256, 0x1400);
        assert_eq!(ctx.memory.read::<[f32; 16]>(0x1400), m);
        {
            let devices = d3d_state().devices.borrow();
            let dev = &devices[&0x5000];
            assert_eq!(dev.transforms.len(), 1);
            assert!(dev.transforms.contains_key(&256));
        }

        // Overwrite through the other id and read it back through 1.
        let mut m2 = m;
        m2[12] = -3.0;
        ctx.memory.write(0x1800u32, m2);
        IDirect3DDevice7::SetTransform(&mut ctx, 0x5000, 256, 0x1800);
        IDirect3DDevice7::GetTransform(&mut ctx, 0x5000, 1, 0x1400);
        assert_eq!(ctx.memory.read::<[f32; 16]>(0x1400), m2);
        assert_eq!(d3d_state().devices.borrow()[&0x5000].transforms.len(), 1);

        // MultiplyTransform through the alias multiplies the same entry.
        let mut k = [0.0f32; 16];
        k[0] = 2.0;
        k[5] = 2.0;
        k[10] = 2.0;
        k[15] = 1.0;
        ctx.memory.write(0x1c00u32, k);
        IDirect3DDevice7::MultiplyTransform(&mut ctx, 0x5000, 1, 0x1c00);
        IDirect3DDevice7::GetTransform(&mut ctx, 0x5000, 256, 0x1400);
        assert_eq!(ctx.memory.read::<[f32; 16]>(0x1400), mat_mul(m2, k));
    }

    fn draw_test_context() -> Context {
        Context {
            cpu: CPU::default(),
            thread_handle: 0,
            thread_id: 0,
            memory: Memory::leak_new(0x20_000),
            blocks: &[],
            cache: BlockCache::default(),
        }
    }

    fn raster_targets() -> RastTargets {
        RastTargets {
            rt_surface: 0,
            rt_addr: 0x8000,
            rt_width: 16,
            rt_height: 16,
            rt_bpp: 2,
            tex_addr: 0,
            tex_width: 0,
            tex_height: 0,
            tex_bpp: 0,
            tex_fmt: TEXFMT_RGB565,
            mag_filter: 1,
            min_filter: 1,
            tex_mips: Arc::default(),
            zbuf_addr: 0,
            zbuf_width: 0,
            zbuf_height: 0,
            zbuf_bpp: 0,
            zbuf_mask: 0,
            cull: 0,
            zenable: 0,
            zwrite: 0,
            zfunc: 8,
            alpha_blend: 0,
            src_blend: 2,
            dst_blend: 1,
            alpha_test: 0,
            alpha_func: 8,
            alpha_ref: 0,
            flat_shade: false,
            fog_rgb: (0, 0, 0),
            fog_start: 0.0,
            fog_end: 1.0,
            fog_linear: false,
            color_op: 4,
            color_arg1: 2,
            color_arg2: 1,
            alpha_op: 4,
            alpha_arg1: 2,
            alpha_arg2: 1,
            tex_mod_diff: true,
            uses_specular: false,
            tfactor: 0xffff_ffff,
            dither: false,
            tex_matrix: None,
            addr_u: 1,
            addr_v: 1,
            mvp: [0.0; 16],
            vp: (0.0, 0.0, 16.0, 16.0, 0.0, 1.0, true),
            lighting: None,
        }
    }

    #[test]
    fn span_attributes_sample_at_the_pixel_center() {
        // Regression: the stepped attribute accumulators are read at the
        // pixel's own center, not one gradient step ahead. With u = x/4
        // over a 4x1 red/green/blue/white texture, pixel px's center lands
        // on texel px; a one-pixel shift wraps to a different texel.
        let mut memory = Memory::leak_new(0x1_0000);
        let tex = [
            pack_565(255, 0, 0),
            pack_565(0, 255, 0),
            pack_565(0, 0, 255),
            pack_565(255, 255, 255),
        ];
        for (i, p) in tex.iter().enumerate() {
            memory.write::<u16>(0x4000 + i as u32 * 2, *p);
        }
        let v = |x: f32, y: f32, u: f32| RhwVertex {
            x,
            y,
            z: 0.0,
            w: 1.0,
            diffuse: 0xffff_ffff,
            specular: 0,
            u,
            v: 0.5,
            u_w: u,
            v_w: 0.5,
        };
        let mut t = raster_targets();
        t.tex_addr = 0x4000;
        t.tex_width = 4;
        t.tex_height = 1;
        t.tex_bpp = 2;
        let tris: Vec<TriSetup> = [[v(0.0, 0.0, 0.0), v(8.0, 0.0, 2.0), v(0.0, 8.0, 0.0)]]
            .iter()
            .filter_map(|&[a, b, c]| tri_setup(a, b, c, &t))
            .collect();
        let (min_y, max_y) = row_range(&tris, &[], t.rt_height);
        let (cls_tris, cls_off) = bucket_tris(&tris, Vec::new());
        let cmd = DrawCmd {
            prim: 4,
            fvf: 0x1c4,
            vcount: 3,
            t,
            zbuf_addr: 0,
            zbuf_mask: 0,
            zstride: 0,
            stride: 32,
            tris,
            seg_verts: Vec::new(),
            cls_tris,
            cls_off,
            fill: None,
            copy: None,
            min_y,
            max_y,
            pixels_written: AtomicU32::new(0),
            last_color: AtomicU32::new(0),
            probe_hit: AtomicBool::new(false),
            probe_miss: AtomicBool::new(false),
        };
        render_band(&cmd, PixMem::new(&memory.bytes[..]), -1);
        for (px, want) in tex.iter().enumerate() {
            assert_eq!(memory.read::<u16>(0x8000 + px as u32 * 2), *want, "px {px}");
        }
    }

    #[test]
    #[ignore = "benchmark"]
    fn raster_mm2_shape_bench() {
        // MM2-shaped workload: a 640x480 RGB565+z16 target under the
        // dominant in-race state (tex*diffuse, dither, ONE/ONE blend),
        // dominated by ~1-4-row sliver tris plus some large polys.
        struct R(u64);
        impl R {
            fn u(&mut self) -> u64 {
                self.0 = self
                    .0
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                self.0 >> 33
            }
            fn f(&mut self, lo: f32, hi: f32) -> f32 {
                // u() yields the top 31 bits; normalize by its own range
                // (u64::MAX >> 33 == 2^31 - 1) so the sample spans [0,1].
                lo + (hi - lo) * (self.u() as f64 / (u64::MAX >> 33) as f64) as f32
            }
        }
        let mut r = R(0x9e3779b97f4a7c15);
        const TEX: u32 = 0x2_0000;
        const ZBUF: u32 = 0x10_0000;
        const RT: u32 = 0x18_0000;
        const RW: u32 = 640;
        const RH: u32 = 480;
        let mut memory = Memory::leak_new(0x40_0000);
        for a in (0x1_0000u32..0x40_0000).step_by(4) {
            memory.write::<u32>(a, r.u() as u32);
        }
        let mut t = raster_targets();
        t.rt_addr = RT;
        t.rt_width = RW;
        t.rt_height = RH;
        t.tex_addr = TEX;
        t.tex_width = 64;
        t.tex_height = 64;
        t.tex_bpp = 2;
        t.zbuf_addr = ZBUF;
        t.zbuf_width = RW;
        t.zbuf_height = RH;
        t.zbuf_bpp = 2;
        t.zbuf_mask = 0xffff;
        t.zenable = 1;
        t.zwrite = 1;
        t.zfunc = 8;
        // The dominant in-race state: SELECTARG1(TEXTURE) on both pipes,
        // SRCALPHA/INVSRCALPHA blend, flat shade, no dither.
        t.mag_filter = 2;
        t.min_filter = 2;
        t.alpha_blend = 1;
        t.src_blend = 5;
        t.dst_blend = 6;
        t.color_op = 2;
        t.color_arg1 = 2;
        t.alpha_op = 2;
        t.alpha_arg1 = 2;
        t.tex_mod_diff = false;
        t.flat_shade = true;
        t.dither = false;
        let v = |r: &mut R, cx: f32, cy: f32, w2: f32, h2: f32| {
            let (u, v) = (r.f(0.0, 1.0), r.f(0.0, 1.0));
            RhwVertex {
                x: cx + r.f(-w2, w2),
                y: cy + r.f(-h2, h2),
                z: r.f(0.0, 1.0),
                w: 1.0,
                diffuse: (r.u() >> 1) as u32,
                specular: 0,
                u,
                v,
                u_w: u,
                v_w: v,
            }
        };
        let mut tris = Vec::new();
        for _ in 0..60000 {
            let (w2, h2) = if r.u().is_multiple_of(4) {
                (r.f(40.0, 200.0), r.f(8.0, 60.0))
            } else {
                (r.f(4.0, 30.0), r.f(0.5, 3.0))
            };
            let (cx, cy) = (r.f(0.0, RW as f32), r.f(0.0, RH as f32));
            tris.push([
                v(&mut r, cx, cy, w2, h2),
                v(&mut r, cx, cy, w2, h2),
                v(&mut r, cx, cy, w2, h2),
            ]);
        }
        let tris: Vec<TriSetup> = tris
            .iter()
            .filter_map(|&[a, b, c]| tri_setup(a, b, c, &t))
            .collect();
        let (min_y, max_y) = row_range(&tris, &[], RH);
        let (cls_tris, cls_off) = bucket_tris(&tris, Vec::new());
        let cmd = DrawCmd {
            prim: 4,
            fvf: 0x1c4,
            vcount: 3,
            t,
            zbuf_addr: ZBUF,
            zbuf_mask: 0xffff,
            zstride: RW * 2,
            stride: RW * 2,
            tris,
            seg_verts: Vec::new(),
            cls_tris,
            cls_off,
            fill: None,
            copy: None,
            min_y,
            max_y,
            pixels_written: AtomicU32::new(0),
            last_color: AtomicU32::new(0),
            probe_hit: AtomicBool::new(false),
            probe_miss: AtomicBool::new(false),
        };
        let iters = 8;
        // warmup
        render_band_sel(&cmd, PixMem::new(&memory.bytes[..]), -1, true);
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            render_band_sel(&cmd, PixMem::new(&memory.bytes[..]), -1, true);
        }
        let el = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        println!(
            "raster_mm2_shape_bench: serial {el:.2} ms/iter ({} px)",
            cmd.pixels_written.load(Ordering::Relaxed) / iters
        );
        // The slotted path is what the parallel pool actually runs: each
        // residue class walks the whole tri list, so the per-visit cost
        // matters as much as covered pixels.
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            for s in 0..32 {
                render_band_sel(&cmd, PixMem::new(&memory.bytes[..]), s, true);
            }
        }
        let el = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        println!("raster_mm2_shape_bench: slotted {el:.2} ms/iter");
    }

    #[test]
    fn simd_span_kernel_matches_scalar_bit_for_bit() {
        // The NEON 4-wide span kernel must be bit-identical to the scalar
        // loop: render the same randomized fast-path draws through both
        // and compare the entire memory image plus the debug counters.
        // (On non-aarch64 hosts the flag is ignored and both runs are the
        // same scalar path, so the test passes trivially.)
        struct R(u64);
        impl R {
            fn u(&mut self) -> u64 {
                self.0 = self
                    .0
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                self.0 >> 33
            }
            fn f(&mut self, lo: f32, hi: f32) -> f32 {
                // u() yields the top 31 bits; normalize by its own range
                // (u64::MAX >> 33 == 2^31 - 1) so the sample spans [0,1].
                lo + (hi - lo) * (self.u() as f64 / (u64::MAX >> 33) as f64) as f32
            }
        }
        let mut r = R(0x243f6a8885a308d3);
        for case in 0..400 {
            const TEX: u32 = 0x2_0000;
            const ZBUF: u32 = 0x4_0000;
            const RT: u32 = 0x6_0000;
            const RW: u32 = 64;
            const RH: u32 = 48;
            // Same deterministic fill for both renders.
            let region_seed = r.0;
            let fill = |mem: &mut Memory| {
                let mut fr = R(region_seed);
                for a in (0x1_0000u32..0x8_0000).step_by(4) {
                    mem.write::<u32>(a, (fr.u() >> 1) as u32);
                }
            };
            let mut memory = Memory::leak_new(0x8_0000);
            fill(&mut memory);
            let mut t = raster_targets();
            t.rt_addr = RT;
            t.rt_width = RW;
            t.rt_height = RH;
            t.tex_addr = if !r.u().is_multiple_of(4) { TEX } else { 0 };
            t.tex_width = 8;
            t.tex_height = 8;
            t.tex_bpp = 2;
            t.mag_filter = 1 + (r.u() % 2) as u32;
            t.min_filter = 1 + (r.u() % 2) as u32;
            t.tex_mips = if r.u().is_multiple_of(3) {
                Arc::from([(TEX + 0x8000, 4, 4), (TEX + 0x8400, 2, 2)])
            } else {
                Arc::default()
            };
            t.zbuf_addr = if !r.u().is_multiple_of(5) { ZBUF } else { 0 };
            t.zbuf_width = RW;
            t.zbuf_height = RH;
            t.zbuf_bpp = 2;
            t.zbuf_mask = [0xffff, 0x7fff, 0][(r.u() % 3) as usize];
            t.zenable = 1;
            t.zwrite = (r.u() % 2) as u32;
            t.zfunc = (1 + r.u() % 8) as u32;
            t.alpha_test = (r.u() % 2) as u32;
            t.alpha_func = (1 + r.u() % 8) as u32;
            t.alpha_ref = (r.u() % 256) as u32;
            t.alpha_blend = (r.u() % 2) as u32;
            let (sb, db) = if r.u().is_multiple_of(2) {
                (5, 6)
            } else {
                (2, 2)
            };
            t.src_blend = sb;
            t.dst_blend = db;
            t.dither = r.u().is_multiple_of(2);
            t.flat_shade = r.u().is_multiple_of(4);
            // Alternate the texture stage between MODULATE(tex*diff) and
            // SELECTARG1(TEXTURE) — both NEON-eligible paths.
            if r.u().is_multiple_of(2) {
                t.color_op = 2;
                t.color_arg1 = 2;
                t.alpha_op = 2;
                t.alpha_arg1 = 2;
                t.tex_mod_diff = false;
            }
            t.fog_linear = r.u().is_multiple_of(3);
            t.fog_rgb = (r.u() as u8, r.u() as u8, r.u() as u8);
            t.fog_start = r.f(0.0, 3.0);
            t.fog_end = t.fog_start + r.f(0.5, 6.0);
            t.addr_u = 1 + (r.u() % 3) as u32;
            t.addr_v = 1 + (r.u() % 3) as u32;
            let uniform_w = !r.u().is_multiple_of(3);
            let v = |r: &mut R| {
                let w = if uniform_w { 1.0 } else { r.f(0.3, 3.0) };
                let (u, v) = (r.f(-2.0, 4.0), r.f(-2.0, 4.0));
                RhwVertex {
                    x: r.f(-8.0, RW as f32 + 8.0),
                    y: r.f(-4.0, RH as f32 + 4.0),
                    z: r.f(0.0, 1.0),
                    w,
                    diffuse: (r.u() >> 1) as u32,
                    specular: 0,
                    u,
                    v,
                    u_w: u * w,
                    v_w: v * w,
                }
            };
            let mut tris = Vec::new();
            for _ in 0..1 + r.u() % 5 {
                tris.push([v(&mut r), v(&mut r), v(&mut r)]);
            }
            let zb = t.zbuf_addr;
            let zmask = t.zbuf_mask;
            let tris: Vec<TriSetup> = tris
                .iter()
                .filter_map(|&[a, b, c]| tri_setup(a, b, c, &t))
                .collect();
            let (min_y, max_y) = row_range(&tris, &[], RH);
            let (cls_tris, cls_off) = bucket_tris(&tris, Vec::new());
            let cmd = DrawCmd {
                prim: 4,
                fvf: 0x1c4,
                vcount: 3,
                t,
                zbuf_addr: zb,
                zbuf_mask: zmask,
                zstride: RW * 2,
                stride: RW * 2,
                tris,
                seg_verts: Vec::new(),
                cls_tris,
                cls_off,
                fill: None,
                copy: None,
                min_y,
                max_y,
                pixels_written: AtomicU32::new(0),
                last_color: AtomicU32::new(0),
                probe_hit: AtomicBool::new(false),
                probe_miss: AtomicBool::new(false),
            };
            render_band_sel(&cmd, PixMem::new(&memory.bytes[..]), -1, false);
            let scalar_bytes = memory.bytes.to_vec();
            let scalar_written = cmd.pixels_written.load(Ordering::Relaxed);
            let scalar_last = cmd.last_color.load(Ordering::Relaxed);

            let mut memory2 = Memory::leak_new(0x8_0000);
            fill(&mut memory2);
            let cmd2 = DrawCmd { t: cmd.t, ..cmd };
            // `..cmd` moves the atomics, which still hold the scalar run's
            // counts — reset them so the SIMD run's counters are alone.
            cmd2.pixels_written.store(0, Ordering::Relaxed);
            cmd2.last_color.store(0, Ordering::Relaxed);
            render_band_sel(&cmd2, PixMem::new(&memory2.bytes[..]), -1, true);
            if scalar_bytes[..] != memory2.bytes[..] {
                let t = &cmd2.t;
                let diffs: Vec<usize> = scalar_bytes
                    .iter()
                    .zip(memory2.bytes.iter())
                    .enumerate()
                    .filter(|(_, (a, b))| a != b)
                    .map(|(i, _)| i)
                    .take(40)
                    .collect();
                eprintln!(
                    "case {case}: {} diffs; first={diffs:?}; state: tex={:#x} fmt={} tw={} th={} mips={} mf={}/{} zb={:#x} zm={:#x} zbpp={} zw={} zf={} abl={} sb={} db={} atest={} afunc={} aref={} dith={} flat={} fog={}",
                    scalar_bytes
                        .iter()
                        .zip(memory2.bytes.iter())
                        .filter(|(a, b)| a != b)
                        .count(),
                    t.tex_addr,
                    t.tex_fmt,
                    t.tex_width,
                    t.tex_height,
                    t.tex_mips.len(),
                    t.min_filter,
                    t.mag_filter,
                    cmd2.zbuf_addr,
                    cmd2.zbuf_mask,
                    t.zbuf_bpp,
                    t.zwrite,
                    t.zfunc,
                    t.alpha_blend,
                    t.src_blend,
                    t.dst_blend,
                    t.alpha_test,
                    t.alpha_func,
                    t.alpha_ref,
                    t.dither,
                    t.flat_shade,
                    t.fog_linear,
                );
                for &d in &diffs[..diffs.len().min(10)] {
                    let loc = if (0x6_0000..0x6_0000 + RW * RH * 2).contains(&(d as u32)) {
                        format!(
                            "px=({},{})",
                            (d as u32 - 0x6_0000) / 2 % RW,
                            (d as u32 - 0x6_0000) / 2 / RW
                        )
                    } else if (0x4_0000..0x6_0000).contains(&(d as u32)) {
                        "zbuf".to_string()
                    } else {
                        "tex/other".to_string()
                    };
                    eprintln!(
                        "  off {d:#x}: scalar={:#04x} simd={:#04x} ({loc})",
                        scalar_bytes[d], memory2.bytes[d],
                    );
                }
            }
            assert_eq!(
                scalar_bytes, memory2.bytes,
                "simd/scalar mismatch in case {case}"
            );
            assert_eq!(scalar_written, cmd2.pixels_written.load(Ordering::Relaxed));
            assert_eq!(scalar_last, cmd2.last_color.load(Ordering::Relaxed));
        }
    }

    #[test]
    #[cfg(target_arch = "aarch64")]
    fn neon_div255_matches_integer_divide() {
        use core::arch::aarch64::*;
        for p in 0..=65025u32 {
            let v = unsafe { neon::div255(vdup_n_u16(p as u16)) };
            let mut out = [0u16; 4];
            unsafe { vst1_u16(out.as_mut_ptr(), v) };
            assert_eq!(out[0] as u32, p / 255, "div255 {p}");
        }
    }

    #[test]
    #[cfg(target_arch = "aarch64")]
    fn neon_conv_565_matches_the_scalar_expansion_for_every_pixel() {
        // Exhaustive over all 2^16 inputs, including the <8-wide tail.
        let mut src = Vec::with_capacity(65536 * 2);
        for v in 0..65536u32 {
            src.extend_from_slice(&(v as u16).to_le_bytes());
        }
        let mut dst = vec![0u8; 65536 * 4];
        unsafe { neon::conv_565(&src, &mut dst) };
        for v in 0..65536u32 {
            let (r, g, b) = (v >> 11, (v >> 5) & 0x3f, v & 0x1f);
            let o = &dst[v as usize * 4..][..4];
            assert_eq!(
                o,
                &[
                    (r << 3 | r >> 2) as u8,
                    (g << 2 | g >> 4) as u8,
                    (b << 3 | b >> 2) as u8,
                    255
                ],
                "conv {v:#06x}"
            );
        }
    }

    #[test]
    fn raster_pool_drains_queued_draws_bit_for_bit() {
        // The streaming scheduler's parallel per-class drain must produce
        // the same image as the serial pass for a queue of draws, and
        // the enqueue path must tolerate workers draining mid-push. The
        // queue is process-global — keep this the only test that uses it.
        const TEX: u32 = 0x2_0000;
        const ZBUF: u32 = 0x10_0000;
        const RT: u32 = 0x18_0000;
        const RW: u32 = 320;
        const RH: u32 = 240;
        struct R(u64);
        impl R {
            fn u(&mut self) -> u64 {
                self.0 = self
                    .0
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                self.0 >> 33
            }
            fn f(&mut self, lo: f32, hi: f32) -> f32 {
                lo + (hi - lo) * (self.u() as f64 / (u64::MAX >> 33) as f64) as f32
            }
        }
        let mut r = R(0x9e3779b97f4a7c15);
        let fill_seed = r.0;
        let fill = |mem: &mut Memory| {
            let mut fr = R(fill_seed);
            for a in (0x1_0000u32..0x20_0000).step_by(4) {
                mem.write::<u32>(a, (fr.u() >> 1) as u32);
            }
        };
        let mut mem_a = Memory::leak_new(0x20_0000);
        fill(&mut mem_a);
        let mut mem_b = Memory::leak_new(0x20_0000);
        fill(&mut mem_b);
        let mut cmds = Vec::new();
        for ci in 0..16 {
            // A deferred Clear queued mid-stream must land between the
            // draws around it identically in serial and pooled order.
            if ci % 4 == 2 {
                let pat = [r.u() as u8; 8];
                let zval = (r.u() >> 8) as u32 & 0x7fff;
                cmds.push(DrawCmd {
                    prim: 0,
                    fvf: 0,
                    vcount: 0,
                    t: RastTargets::default(),
                    zbuf_addr: 0,
                    zbuf_mask: 0,
                    zstride: 0,
                    stride: 0,
                    tris: Vec::new(),
                    seg_verts: Vec::new(),
                    cls_tris: Vec::new(),
                    cls_off: [0; PLAN_MOD + 1],
                    fill: Some(vec![
                        FillJob {
                            addr: RT,
                            pitch: RW * 2,
                            row_bytes: RW * 2,
                            rows: RH,
                            row0: 0,
                            mode: FillMode::Pat { pat, plen: 2 },
                        },
                        FillJob {
                            addr: ZBUF,
                            pitch: RW * 2,
                            row_bytes: RW * 2,
                            rows: RH,
                            row0: 0,
                            mode: FillMode::Masked {
                                val: zval,
                                mask: 0x7fff,
                                bpp: 2,
                            },
                        },
                    ]),
                    copy: None,
                    min_y: 0,
                    max_y: RH as i32,
                    pixels_written: AtomicU32::new(0),
                    last_color: AtomicU32::new(0),
                    probe_hit: AtomicBool::new(false),
                    probe_miss: AtomicBool::new(false),
                });
            }
            let mut t = raster_targets();
            t.rt_addr = RT;
            t.rt_width = RW;
            t.rt_height = RH;
            t.tex_addr = if !r.u().is_multiple_of(4) { TEX } else { 0 };
            t.tex_width = 64;
            t.tex_height = 64;
            t.tex_bpp = 2;
            t.mag_filter = 1 + (r.u() % 2) as u32;
            t.min_filter = 1 + (r.u() % 2) as u32;
            t.zbuf_addr = if !r.u().is_multiple_of(5) { ZBUF } else { 0 };
            t.zbuf_width = RW;
            t.zbuf_height = RH;
            t.zbuf_bpp = 2;
            t.zbuf_mask = 0xffff;
            t.zenable = 1;
            t.zwrite = (r.u() % 2) as u32;
            t.zfunc = (1 + r.u() % 8) as u32;
            t.alpha_test = (r.u() % 2) as u32;
            t.alpha_func = (1 + r.u() % 8) as u32;
            t.alpha_ref = (r.u() % 256) as u32;
            t.alpha_blend = (r.u() % 2) as u32;
            let (sb, db) = if r.u().is_multiple_of(2) {
                (5, 6)
            } else {
                (2, 2)
            };
            t.src_blend = sb;
            t.dst_blend = db;
            t.dither = r.u().is_multiple_of(2);
            t.flat_shade = r.u().is_multiple_of(4);
            // Alternate the texture stage between MODULATE(tex*diff) and
            // SELECTARG1(TEXTURE) — both NEON-eligible paths.
            if r.u().is_multiple_of(2) {
                t.color_op = 2;
                t.color_arg1 = 2;
                t.alpha_op = 2;
                t.alpha_arg1 = 2;
                t.tex_mod_diff = false;
            }
            t.fog_linear = r.u().is_multiple_of(3);
            t.fog_rgb = (r.u() as u8, r.u() as u8, r.u() as u8);
            t.fog_start = r.f(0.0, 3.0);
            t.fog_end = t.fog_start + r.f(0.5, 6.0);
            t.addr_u = 1 + (r.u() % 3) as u32;
            t.addr_v = 1 + (r.u() % 3) as u32;
            let v = |r: &mut R| {
                let (u, v) = (r.f(-2.0, 4.0), r.f(-2.0, 4.0));
                RhwVertex {
                    x: r.f(-8.0, RW as f32 + 8.0),
                    y: r.f(-4.0, RH as f32 + 4.0),
                    z: r.f(0.0, 1.0),
                    w: 1.0,
                    diffuse: (r.u() >> 1) as u32,
                    specular: 0,
                    u,
                    v,
                    u_w: u,
                    v_w: v,
                }
            };
            let mut tris = Vec::new();
            for _ in 0..2 + r.u() % 12 {
                tris.push([v(&mut r), v(&mut r), v(&mut r)]);
            }
            let zb = t.zbuf_addr;
            let tris: Vec<TriSetup> = tris
                .iter()
                .filter_map(|&[a, b, c]| tri_setup(a, b, c, &t))
                .collect();
            let (min_y, max_y) = row_range(&tris, &[], RH);
            let (cls_tris, cls_off) = bucket_tris(&tris, Vec::new());
            cmds.push(DrawCmd {
                prim: 4,
                fvf: 0x1c4,
                vcount: 3,
                t,
                zbuf_addr: zb,
                zbuf_mask: 0xffff,
                zstride: RW * 2,
                stride: RW * 2,
                tris,
                seg_verts: Vec::new(),
                cls_tris,
                cls_off,
                fill: None,
                copy: None,
                min_y,
                max_y,
                pixels_written: AtomicU32::new(0),
                last_color: AtomicU32::new(0),
                probe_hit: AtomicBool::new(false),
                probe_miss: AtomicBool::new(false),
            });
        }
        // Serial reference render into the second image.
        for c in &cmds {
            render_band_sel(c, PixMem::new(&mem_b.bytes[..]), -1, true);
        }
        // Push one at a time so workers drain mid-push — the streaming
        // overlap is the point under test — then flush the tail.
        let pool = raster_pool();
        pool.bytes
            .store(mem_a.bytes.as_ptr() as usize, Ordering::Relaxed);
        pool.nbytes.store(mem_a.bytes.len(), Ordering::Relaxed);
        for c in cmds {
            let i = pool.qlen.load(Ordering::Relaxed);
            pool.slots[i].store(Box::into_raw(Box::new(c)) as usize, Ordering::Relaxed);
            pool.qlen.store(i + 1, Ordering::Release);
            std::sync::atomic::fence(Ordering::SeqCst);
            if pool.parked_n.load(Ordering::Acquire) != 0 && pool.has_claimable() {
                let _p = pool.park.lock().unwrap_or_else(|e| e.into_inner());
                pool.go.notify_all();
            }
            std::thread::yield_now();
        }
        flush_raster(&mut mem_a);
        if mem_a.bytes[..] != mem_b.bytes[..] {
            let diffs: Vec<usize> = mem_a
                .bytes
                .iter()
                .zip(mem_b.bytes.iter())
                .enumerate()
                .filter(|(_, (a, b))| a != b)
                .map(|(i, _)| i)
                .take(40)
                .collect();
            panic!("pool drain differs: first diffs at {diffs:x?}");
        }
    }

    #[test]
    fn merged_draws_render_in_submission_order_around_fills() {
        // submit_cmd merges a draw into the pending command when the
        // render state matches and closes the pending one before a fill
        // or a different-state draw — the merged queue must render the
        // same image as the serial sequence draw,draw,fill,draw.
        const ZBUF: u32 = 0x10_0000;
        const RT: u32 = 0x18_0000;
        const RW: u32 = 320;
        const RH: u32 = 240;
        let mk_targets = |tex: u32| {
            let mut t = raster_targets();
            t.rt_addr = RT;
            t.rt_width = RW;
            t.rt_height = RH;
            t.tex_addr = tex;
            t.zbuf_addr = ZBUF;
            t.zbuf_width = RW;
            t.zbuf_height = RH;
            t.zbuf_bpp = 2;
            t.zbuf_mask = 0xffff;
            t.zenable = 1;
            t.zwrite = 1;
            t.zfunc = 4;
            t
        };
        let mk_cmd = |tex: u32, y0: f32, y1: f32| {
            let t = mk_targets(tex);
            let v = |x: f32, y: f32| RhwVertex {
                x,
                y,
                z: 0.5,
                w: 1.0,
                diffuse: 0xff22_ee99,
                specular: 0,
                u: 0.0,
                v: 0.0,
                u_w: 0.0,
                v_w: 0.0,
            };
            let tris: Vec<TriSetup> = [[v(10.0, y0), v(300.0, y0), v(300.0, y1)]]
                .iter()
                .filter_map(|&[a, b, c]| tri_setup(a, b, c, &t))
                .collect();
            let (min_y, max_y) = row_range(&tris, &[], RH);
            let (cls_tris, cls_off) = bucket_tris(&tris, Vec::new());
            DrawCmd {
                prim: 4,
                fvf: 0x1c4,
                vcount: 3,
                t,
                zbuf_addr: ZBUF,
                zbuf_mask: 0xffff,
                zstride: RW * 2,
                stride: RW * 2,
                tris,
                seg_verts: Vec::new(),
                cls_tris,
                cls_off,
                fill: None,
                copy: None,
                min_y,
                max_y,
                pixels_written: AtomicU32::new(0),
                last_color: AtomicU32::new(0),
                probe_hit: AtomicBool::new(false),
                probe_miss: AtomicBool::new(false),
            }
        };
        let fill_cmd = || DrawCmd {
            prim: 0,
            fvf: 0,
            vcount: 0,
            t: RastTargets::default(),
            zbuf_addr: 0,
            zbuf_mask: 0,
            zstride: 0,
            stride: 0,
            tris: Vec::new(),
            seg_verts: Vec::new(),
            cls_tris: Vec::new(),
            cls_off: [0; PLAN_MOD + 1],
            fill: Some(vec![FillJob {
                addr: ZBUF,
                pitch: RW * 2,
                row_bytes: RW * 2,
                rows: RH,
                row0: 0,
                mode: FillMode::Pat {
                    pat: [0x41; 8],
                    plen: 2,
                },
            }]),
            copy: None,
            min_y: 0,
            max_y: RH as i32,
            pixels_written: AtomicU32::new(0),
            last_color: AtomicU32::new(0),
            probe_hit: AtomicBool::new(false),
            probe_miss: AtomicBool::new(false),
        };
        let mut mem_a = Memory::leak_new(0x20_0000);
        let mut mem_b = Memory::leak_new(0x20_0000);
        for i in (0..0x20_0000u32).step_by(4) {
            mem_a.write::<u32>(i, 0x5151_5151);
            mem_b.write::<u32>(i, 0x5151_5151);
        }
        // Serial reference: A, B, fill, C — where B differs only in rows
        // from A (merges) and C has a different texture (does not).
        let c1 = mk_cmd(0, 0.0, 60.0);
        let c2 = mk_cmd(0, 120.0, 180.0);
        let fc = fill_cmd();
        let c3 = mk_cmd(0x2_0000, 200.0, 230.0);
        for c in [c1, c2, fc, c3] {
            render_band_sel(&c, PixMem::new(&mem_b.bytes[..]), -1, true);
        }
        // Queued path: B merges into pending A; the fill closes and
        // follows it; C keeps a different state and stays separate.
        fn submit_cmd(mem: &mut Memory, cmd: DrawCmd) {
            if cmd.fill.is_some() {
                let spans = cmd_spans(&cmd);
                submit_fill(mem, cmd, spans);
            } else {
                submit_draw(mem, cmd);
            }
        }
        submit_cmd(&mut mem_a, mk_cmd(0, 0.0, 60.0));
        submit_cmd(&mut mem_a, mk_cmd(0, 120.0, 180.0));
        submit_cmd(&mut mem_a, fill_cmd());
        submit_cmd(&mut mem_a, mk_cmd(0x2_0000, 200.0, 230.0));
        flush_raster(&mut mem_a);
        assert!(
            mem_a.bytes[..] == mem_b.bytes[..],
            "merged queue output differs from the serial sequence"
        );
    }

    #[test]
    fn aligned_copy_reads_queued_writes_without_flush() {
        // A deferred blit whose src row0 shares the dst row0's residue
        // reads each src row in the same class its queued writers ran
        // in — the hazard check must not flush, and per-class order
        // still delivers the drawn pixels to the copy. The misaligned
        // variant flushes first (drained queue before its push).
        const RT: u32 = 0x18_0000;
        const DST: u32 = 0x30_0000;
        const RW: u32 = 64;
        const RH: u32 = 64;
        let mk_draw = || {
            let mut t = raster_targets();
            t.rt_addr = RT;
            t.rt_width = RW;
            t.rt_height = RH;
            let v = |x: f32, y: f32| RhwVertex {
                x,
                y,
                z: 0.5,
                w: 1.0,
                diffuse: 0xff12_3456,
                specular: 0,
                u: 0.0,
                v: 0.0,
                u_w: 0.0,
                v_w: 0.0,
            };
            let tris: Vec<TriSetup> = [
                [v(0.0, 0.0), v(64.0, 0.0), v(0.0, 64.0)],
                [v(64.0, 0.0), v(64.0, 64.0), v(0.0, 64.0)],
            ]
            .iter()
            .filter_map(|&[a, b, c]| tri_setup(a, b, c, &t))
            .collect();
            let (min_y, max_y) = row_range(&tris, &[], RH);
            let (cls_tris, cls_off) = bucket_tris(&tris, Vec::new());
            DrawCmd {
                prim: 4,
                fvf: 0x1c4,
                vcount: 6,
                t,
                zbuf_addr: 0,
                zbuf_mask: 0,
                zstride: 0,
                stride: RW * 2,
                tris,
                seg_verts: Vec::new(),
                cls_tris,
                cls_off,
                fill: None,
                copy: None,
                min_y,
                max_y,
                pixels_written: AtomicU32::new(0),
                last_color: AtomicU32::new(0),
                probe_hit: AtomicBool::new(false),
                probe_miss: AtomicBool::new(false),
            }
        };
        let mk_copy = |src_row0: u32| DrawCmd {
            prim: 0,
            fvf: 0,
            vcount: 0,
            t: RastTargets::default(),
            zbuf_addr: 0,
            zbuf_mask: 0,
            zstride: 0,
            stride: 0,
            tris: Vec::new(),
            seg_verts: Vec::new(),
            cls_tris: Vec::new(),
            cls_off: [0; PLAN_MOD + 1],
            fill: Some(vec![FillJob {
                addr: DST,
                pitch: RW * 2,
                row_bytes: RW * 2,
                rows: RH,
                row0: 0,
                mode: FillMode::Copy {
                    src: RT,
                    src_row0,
                    src_pitch: RW * 2,
                    bpp: 2,
                    key: None,
                },
            }]),
            copy: None,
            min_y: 0,
            max_y: RH as i32,
            pixels_written: AtomicU32::new(0),
            last_color: AtomicU32::new(0),
            probe_hit: AtomicBool::new(false),
            probe_miss: AtomicBool::new(false),
        };
        let w = DST..DST + RH * RW * 2;
        let r = RT..RT + RH * RW * 2;

        // Aligned: no flush — the pending draw pushes (its RT write span
        // registers) and the copy holds back in the pending slot; a
        // flush would have cleared the draw's span first.
        let mut mem = Memory::leak_new(0x40_0000);
        submit_draw(&mut mem, mk_draw());
        submit_fill(
            &mut mem,
            mk_copy(0),
            (vec![w.clone()], vec![(r.clone(), false)]),
        );
        let q_rts = d3d_state()
            .raster_rt_spans
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert!(
            q_rts.iter().any(|s| s.start == RT),
            "aligned copy flushed the queued draw"
        );
        drop(q_rts);
        flush_raster(&mut mem);
        assert!(
            mem.bytes[DST as usize..(DST + RH * RW * 2) as usize]
                == mem.bytes[RT as usize..(RT + RH * RW * 2) as usize],
            "aligned copy did not see the queued draw's output"
        );

        // Misaligned: the hazard flushes the queued draw — its RT span
        // is gone, and the pushed copy registered only its own dst span.
        let mut mem = Memory::leak_new(0x40_0000);
        submit_draw(&mut mem, mk_draw());
        submit_fill(&mut mem, mk_copy(8), (vec![w], vec![(r, true)]));
        let q_rts = d3d_state()
            .raster_rt_spans
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert!(
            q_rts.iter().all(|s| s.start == DST),
            "misaligned copy shared the queue with the draw"
        );
        drop(q_rts);
        flush_raster(&mut mem);
        assert!(
            mem.bytes[DST as usize..(DST + RH * RW * 2) as usize]
                == mem.bytes[RT as usize..(RT + RH * RW * 2) as usize],
            "misaligned copy lost the queued draw's output"
        );
    }

    #[test]
    fn fill_modes_write_pattern_and_masked_fields() {
        // Pat repeats its byte pattern; Masked rewrites only the masked
        // field of each element and preserves the rest (a stencil byte).
        let mut buf = vec![0u8; 16];
        apply_fill(
            &mut buf,
            FillMode::Pat {
                pat: [0x12, 0x34, 0, 0, 0, 0, 0, 0],
                plen: 2,
            },
        );
        assert_eq!(buf, [0x12u8, 0x34].repeat(8));
        apply_fill(
            &mut buf,
            FillMode::Masked {
                val: 0x00_4433,
                mask: 0x00FF_FFFF,
                bpp: 4,
            },
        );
        // 0x34123412 & !0x00FF_FFFF | 0x4433 keeps the top byte.
        assert_eq!(buf, 0x3400_4433u32.to_le_bytes().repeat(4));
    }

    #[test]
    fn queued_fill_partitions_rows_by_class() {
        // Serial (slot -1) and per-class renders must produce identical
        // bytes — each class writes exactly its own residue rows.
        let jobs = vec![
            FillJob {
                addr: 0x800,
                pitch: 16,
                row_bytes: 16,
                rows: 100,
                row0: 0,
                mode: FillMode::Pat {
                    pat: [0x5A; 8],
                    plen: 2,
                },
            },
            FillJob {
                addr: 0x4000,
                pitch: 8,
                row_bytes: 8,
                rows: 37,
                row0: 0,
                mode: FillMode::Masked {
                    val: 0xBEEF,
                    mask: 0xFFFF,
                    bpp: 2,
                },
            },
        ];
        let mut a = Memory::leak_new(0x1_0000);
        let mut b = Memory::leak_new(0x1_0000);
        for i in (0..0x1_0000u32).step_by(4) {
            a.write::<u32>(i, i);
            b.write::<u32>(i, i);
        }
        render_fill(&jobs, PixMem::new(&a.bytes[..]), -1);
        for s in 0..PLAN_MOD {
            render_fill(&jobs, PixMem::new(&b.bytes[..]), s as i32);
        }
        assert!(a.bytes[..] == b.bytes[..], "class-partitioned fill differs");
    }

    #[test]
    fn mip_level_matches_log2_round() {
        // The bit-pattern level must equal `log2f().round()` everywhere.
        // Sweep every exponent with mantissas bracketing the sqrt(2)
        // boundary (the only place they could disagree), then a broad
        // random sweep over positive finite floats.
        let sqrt2m = f32::sqrt(2.0).to_bits() & 0x7f_ffff;
        assert_eq!(sqrt2m, 0x35_04f3);
        let want = |r: f32| r.max(1e-9).log2().round().max(0.0) as usize;
        for e in 0..255u32 {
            for dm in -1500..=1500i64 {
                let m = (sqrt2m as i64 + dm).clamp(0, 0x7f_ffff) as u32;
                let r = f32::from_bits((e << 23) | m);
                assert_eq!(mip_level(r), want(r), "rho={r:e}");
            }
        }
        let mut s = 0x9e3779b97f4a7c15u64;
        for _ in 0..2_000_000 {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let r = f32::from_bits((s >> 33) as u32 & 0x7fff_ffff);
            if r > 0.0 && r.is_finite() {
                assert_eq!(mip_level(r), want(r), "rho={r:e}");
            }
        }
    }

    const DRAW_D3D: u32 = 0x5000;
    const DRAW_DEV: u32 = 0x6000;

    fn draw_test_device() {
        d3d_state().devices.borrow_mut().clear();
        d3d_state()
            .devices
            .borrow_mut()
            .insert(DRAW_DEV, Device::new(DRAW_DEV, DRAW_D3D, 0));
        d3d_state().d3d7_objects.borrow_mut().insert(DRAW_D3D, 1);
    }

    #[test]
    fn vb_draws_validate_the_vertex_buffer_handle() {
        // The VB draws resolve lpd3dVertexBuffer through vertex_buffers;
        // an unregistered handle is rejected before the rasterizer runs.
        let mut ctx = draw_test_context();
        draw_test_device();
        d3d_state().vertex_buffers.borrow_mut().clear();
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x10000);
        }
        unsafe {
            IDirect3DVertexBuffer7::VTABLE = 0x1234;
        }
        const DESC: u32 = 0x1000;
        const PPV: u32 = 0x2000;
        ctx.memory.write(
            DESC,
            D3DVERTEXBUFFERDESC {
                dwSize: std::mem::size_of::<D3DVERTEXBUFFERDESC>() as u32,
                dwCaps: 0,
                dwFVF: 0x112,
                dwNumVertices: 4,
            },
        );
        assert_eq!(
            IDirect3D7::CreateVertexBuffer(&mut ctx, 0, DESC, PPV, 0),
            crate::ddraw::DD::OK
        );
        let vb = ctx.memory.read::<u32>(PPV);
        assert_ne!(vb, 0);

        // Unknown buffer handles are rejected on both VB entry points.
        assert_eq!(
            IDirect3DDevice7::DrawPrimitiveVB(&mut ctx, DRAW_DEV, 4, 0xdead, 0, 4, 0),
            crate::ddraw::DD::ERR_INVALIDPARAMS
        );
        assert_eq!(
            IDirect3DDevice7::DrawIndexedPrimitiveVB(
                &mut ctx, DRAW_DEV, 4, 0xdead, 0, 4, 0x2800, 3, 0
            ),
            crate::ddraw::DD::ERR_INVALIDPARAMS
        );

        // Valid handles dispatch into the rasterizer (which bails on the
        // absent render target) and report OK.
        assert_eq!(
            IDirect3DDevice7::DrawPrimitiveVB(&mut ctx, DRAW_DEV, 4, vb, 0, 4, 0),
            crate::ddraw::DD::OK
        );
        for (i, v) in [0u16, 1, 2].iter().enumerate() {
            ctx.memory.write::<u16>(0x2800 + i as u32 * 2, *v);
        }
        assert_eq!(
            IDirect3DDevice7::DrawIndexedPrimitiveVB(&mut ctx, DRAW_DEV, 4, vb, 0, 4, 0x2800, 3, 0),
            crate::ddraw::DD::OK
        );
    }

    #[test]
    fn strided_draws_validate_descriptor_and_stream_ranges() {
        // The strided draws repack a _D3DDRAWPRIMITIVESTRIDEDDATA; the
        // descriptor and every live stream must sit inside guest memory.
        let mut ctx = draw_test_context();
        draw_test_device();

        // A null descriptor is rejected outright.
        assert_eq!(
            IDirect3DDevice7::DrawPrimitiveStrided(&mut ctx, DRAW_DEV, 4, 0x112, 0, 4, 0),
            crate::ddraw::DD::ERR_INVALIDPARAMS
        );
        assert_eq!(
            IDirect3DDevice7::DrawIndexedPrimitiveStrided(
                &mut ctx, DRAW_DEV, 4, 0x112, 0, 4, 0x2800, 3, 0
            ),
            crate::ddraw::DD::ERR_INVALIDPARAMS
        );

        // FVF 0x112 = XYZ|NORMAL|TEX1: position at 0x3000 stride 12,
        // normal at 0x3400 stride 12, texcoord0 at 0x3800 stride 8.
        const ARR: u32 = 0x2800;
        for (off, val) in [
            (0u32, 0x3000u32),
            (4, 12),
            (8, 0x3400),
            (12, 12),
            (32, 0x3800),
            (64, 8),
        ] {
            ctx.memory.write::<u32>(ARR + off, val);
        }
        assert_eq!(
            IDirect3DDevice7::DrawPrimitiveStrided(&mut ctx, DRAW_DEV, 4, 0x112, ARR, 4, 0),
            crate::ddraw::DD::OK
        );
        for (i, v) in [0u16, 1, 2].iter().enumerate() {
            ctx.memory.write::<u16>(0x2900 + i as u32 * 2, *v);
        }
        assert_eq!(
            IDirect3DDevice7::DrawIndexedPrimitiveStrided(
                &mut ctx, DRAW_DEV, 4, 0x112, ARR, 4, 0x2900, 3, 0
            ),
            crate::ddraw::DD::OK
        );

        // A stream pointer outside emulated memory fails the span check.
        ctx.memory.write::<u32>(ARR + 8, 0xdead_0000);
        assert_eq!(
            IDirect3DDevice7::DrawPrimitiveStrided(&mut ctx, DRAW_DEV, 4, 0x112, ARR, 4, 0),
            crate::ddraw::DD::ERR_INVALIDPARAMS
        );
    }

    #[test]
    fn lit_vertex_accumulates_directional_diffuse_and_scene_ambient() {
        // A directional light (kind 3) facing the vertex normal adds
        // diffuse*material on top of emissive + ambient*scene; a normal
        // facing away only keeps the ambient/emissive floor.
        let mut raw = [0u8; D3DLIGHT7_SIZE];
        let put = |o: usize, v: f32, raw: &mut [u8; D3DLIGHT7_SIZE]| {
            raw[o..o + 4].copy_from_slice(&v.to_le_bytes());
        };
        raw[0..4].copy_from_slice(&3u32.to_le_bytes()); // D3DLIGHT_DIRECTIONAL
        put(4, 1.0, &mut raw); // diffuse r
        put(8, 0.5, &mut raw); // diffuse g
        put(12, 0.25, &mut raw); // diffuse b
        put(72, -1.0, &mut raw); // direction (0,0,-1): light travels -z
        let mut lights = [LitLight::default(); MAX_LIGHTS];
        lights[0] = parse_light(&raw);
        let lit = Lighting {
            ambient: [1.0, 0.1, 0.1, 0.1],
            material: D3DMATERIAL7 {
                diffuse: [1.0, 1.0, 1.0, 1.0],
                ambient: [1.0, 1.0, 1.0, 1.0],
                specular: [0.0; 4],
                emissive: [0.0; 4],
                power: 0.0,
            },
            power: 0.0,
            lights,
            nlights: 1,
            wv: [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ],
            local_viewer: true,
        };

        // Normal toward the light: diffuse saturates red, keeps 0.5/0.25
        // ratios on green/blue above the 0.1 ambient floor.
        let (d, _s) = lit_vertex([0.0, 0.0, 1.0], [0.0, 0.0, 0.0], &lit);
        assert_eq!((d >> 16) & 0xff, 255);
        assert!(((d >> 8) & 0xff) > 140 && ((d >> 8) & 0xff) < 170);
        assert!((d & 0xff) > 75 && (d & 0xff) < 100);
        assert_eq!((d >> 24) & 0xff, 255); // material alpha

        // Normal facing away: only the ambient floor survives.
        let (d2, _s2) = lit_vertex([0.0, 0.0, -1.0], [0.0, 0.0, 0.0], &lit);
        assert_eq!((d2 >> 16) & 0xff, 25);
        assert_eq!((d2 >> 8) & 0xff, 25);
        assert_eq!(d2 & 0xff, 25);
    }

    #[test]
    fn build_lighting_collects_only_enabled_lights_in_view_space() {
        let mut device = Device::new(0x1, 0x2, 0);
        // View matrix translates +100 on x so world positions move to
        // view space; directions pass through the rotation only.
        let mut view = [0.0f32; 16];
        for i in 0..4 {
            view[i * 4 + i] = 1.0;
        }
        view[12] = 100.0;
        device.transforms.insert(2, view);

        let mut raw = [0u8; D3DLIGHT7_SIZE];
        let put = |o: usize, v: f32, raw: &mut [u8; D3DLIGHT7_SIZE]| {
            raw[o..o + 4].copy_from_slice(&v.to_le_bytes());
        };
        raw[0..4].copy_from_slice(&1u32.to_le_bytes()); // D3DLIGHT_POINT
        put(52, 5.0, &mut raw); // position x
        device.lights.insert(0, raw);
        device.lights_enabled.insert(0, true);
        device.lights_enabled.insert(1, false); // disabled: skipped
        device.lights_enabled.insert(2, true); // enabled but unset: skipped

        let lighting = build_lighting(&device, 0, false);
        assert_eq!(lighting.nlights, 1);
        assert_eq!(lighting.lights[0].position[0], 105.0);
    }
}
