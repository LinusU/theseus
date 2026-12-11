//! Bridge Direct3D 7 state to the fixed-function wgpu renderer.

mod lighting;

use std::{
    borrow::Cow,
    sync::{Mutex, OnceLock},
};

use runtime::{Context, Memory};

use super::{DD, Device, d3d_state, position_size, texcoord_count, texcoord_size, vertex_size};
use crate::ddraw::{PackedColor, Surface, Target, gpu, is_rgb565, pack_rgb565, state};

struct BoundTarget {
    surface: u32,
    generation: u64,
    dirty: bool,
}

struct Renderer {
    gpu: gpu::Gpu,
    target: Option<BoundTarget>,
}

static RENDERER: OnceLock<Option<Mutex<Renderer>>> = OnceLock::new();
const COLOR_KEY_VARIANT: u64 = 1 << 32;

impl Renderer {
    fn sync(&mut self, mem: &mut Memory, surface: &mut Surface) -> bool {
        let Some(target) = self.target.as_mut() else {
            return false;
        };
        if target.surface != surface.addr || !target.dirty {
            return false;
        }
        let Some(pixels) = self.gpu.read() else {
            return false;
        };
        let addr = surface.lock_pixels(mem);
        let size = surface.bytes_per_pixel as usize;
        let len = surface.width as usize * surface.height as usize * size;
        let dest = &mut mem[addr..][..len];
        if size == 4
            && surface.format.dwRBitMask == 0xff
            && surface.format.dwRGBAlphaBitMask == 0xff000000
        {
            dest.copy_from_slice(&pixels);
        } else if is_rgb565(&surface.format) {
            for (dst, src) in dest.chunks_exact_mut(2).zip(pixels.chunks_exact(4)) {
                dst.copy_from_slice(&pack_rgb565(src[0], src[1], src[2]).to_le_bytes());
            }
        } else {
            let channels = PackedColor::new(&surface.format);
            for (dst, src) in dest.chunks_exact_mut(size).zip(pixels.chunks_exact(4)) {
                let raw = channels.pack(src.try_into().unwrap()).to_le_bytes();
                dst.copy_from_slice(&raw[..size]);
            }
        }
        surface.mark_changed();
        target.generation = surface.generation;
        target.dirty = false;
        true
    }

    fn bind(&mut self, mem: &mut Memory, address: u32) -> Result<(), DD> {
        let surfaces = state().surf.borrow();
        let Some(surface) = surfaces.get(&address) else {
            return Err(DD::ERR_INVALIDPARAMS);
        };
        let surface = surface.borrow();
        if !(2..=4).contains(&surface.bytes_per_pixel) || surface.format.dwFlags & 0x40 == 0 {
            return Err(DD::ERR_UNSUPPORTED);
        }
        let same_target = self
            .target
            .as_ref()
            .is_some_and(|target| target.surface == address);
        if same_target && self.target.as_ref().unwrap().generation == surface.generation {
            return Ok(());
        }
        if !same_target {
            if let Some(old) = self
                .target
                .as_ref()
                .and_then(|target| surfaces.get(&target.surface))
            {
                self.sync(mem, &mut old.borrow_mut());
            }
            self.gpu.set_target_size(surface.width, surface.height);
            self.gpu.clear(None, Some([0.0; 4]), Some(1.0));
        }
        if let Some(pixels) = surface.to_rgba(mem, &surface.palette) {
            self.gpu.upload(&pixels);
        }
        self.target = Some(BoundTarget {
            surface: address,
            generation: surface.generation,
            dirty: false,
        });
        Ok(())
    }
}

pub(in crate::ddraw) fn sync_surface(mem: &mut Memory, surface: &mut Surface) -> bool {
    let Some(Some(renderer)) = RENDERER.get() else {
        return false;
    };
    renderer.lock().unwrap().sync(mem, surface)
}

pub(in crate::ddraw) fn forget_surface(address: u32) {
    let Some(Some(renderer)) = RENDERER.get() else {
        return;
    };
    let mut renderer = renderer.lock().unwrap();
    let key = u64::from(address);
    renderer.gpu.forget_texture(key);
    renderer.gpu.forget_texture(key | COLOR_KEY_VARIANT);
    if renderer
        .target
        .as_ref()
        .is_some_and(|target| target.surface == address)
    {
        renderer.target = None;
    }
}

fn with_target(
    mem: &mut Memory,
    address: u32,
    op: impl FnOnce(&mut gpu::Gpu, &Memory) -> Result<(), DD>,
) -> DD {
    let Some(renderer) = RENDERER
        .get_or_init(|| gpu::Gpu::new().map(|gpu| Mutex::new(Renderer { gpu, target: None })))
    else {
        return DD::ERR_UNSUPPORTED;
    };
    let mut renderer = renderer.lock().unwrap();
    if let Err(error) = renderer
        .bind(mem, address)
        .and_then(|()| op(&mut renderer.gpu, mem))
    {
        return error;
    }
    renderer.target.as_mut().unwrap().dirty = true;
    DD::OK
}

pub(super) fn clear(
    ctx: &mut Context,
    device: &Device,
    count: u32,
    rects: u32,
    flags: u32,
    color: u32,
    depth: f32,
) -> DD {
    let surfaces = state().surf.borrow();
    let Some(surface) = surfaces.get(&device.render_target) else {
        return DD::ERR_INVALIDPARAMS;
    };
    let (width, height) = {
        let surface = surface.borrow();
        (surface.width, surface.height)
    };
    drop(surfaces);
    if flags & !3 != 0 {
        return DD::ERR_UNSUPPORTED;
    }
    let color = (flags & 1 != 0).then(|| argb(color));
    let depth = (flags & 2 != 0).then_some(depth);
    let mut regions = Vec::new();
    if count == 0 {
        let rect = device.viewport.map(|view| {
            [
                view.dwX,
                view.dwY,
                view.dwX.saturating_add(view.dwWidth),
                view.dwY.saturating_add(view.dwHeight),
            ]
        });
        regions.push(rect);
    } else {
        let Some(rects) = guest_bytes(&ctx.memory, rects, count, 16) else {
            return DD::ERR_INVALIDPARAMS;
        };
        for rect in rects.chunks_exact(16) {
            regions.push(Some([
                int(rect, 0).min(width),
                int(rect, 4).min(height),
                int(rect, 8).min(width),
                int(rect, 12).min(height),
            ]));
        }
    }
    with_target(&mut ctx.memory, device.render_target, |gpu, _| {
        for rect in regions {
            if rect.is_none_or(|[x0, y0, x1, y1]| x0 < x1 && y0 < y1) {
                gpu.clear(rect, color, depth);
            }
        }
        Ok(())
    })
}

pub(super) enum Vertices {
    Interleaved(u32),
    Strided(u32),
}

impl Vertices {
    fn read<'a>(self, memory: &'a Memory, count: u32, fvf: u32) -> Option<Cow<'a, [u8]>> {
        match self {
            Self::Interleaved(address) => {
                guest_bytes(memory, address, count, vertex_size(fvf)).map(Cow::Borrowed)
            }
            Self::Strided(_) if count == 0 => Some(Cow::Borrowed(&[])),
            Self::Strided(address) => unpack_strided(memory, address, count, fvf).map(Cow::Owned),
        }
    }
}

fn unpack_strided(memory: &Memory, address: u32, count: u32, fvf: u32) -> Option<Vec<u8>> {
    // D3DDRAWPRIMITIVESTRIDEDDATA has four fixed streams and eight texture
    // coordinate streams. Each entry contains a 32-bit pointer and stride.
    let streams = guest_bytes(memory, address, 12, 8)?;
    let mut sizes = [0; 12];
    sizes[0] = position_size(fvf);
    sizes[1] = if fvf & 0x010 != 0 { 12 } else { 0 };
    sizes[2] = if fvf & 0x040 != 0 { 4 } else { 0 };
    sizes[3] = if fvf & 0x080 != 0 { 4 } else { 0 };
    for i in 0..texcoord_count(fvf) {
        sizes[4 + i as usize] = texcoord_size(fvf, i);
    }
    let stride = vertex_size(fvf);
    let size = count.checked_mul(stride)? as usize;
    if size > memory.bytes.len() {
        return None;
    }
    let mut vertices = vec![0; size];
    let mut offset = 0;
    for (element, size) in streams.chunks_exact(8).zip(sizes) {
        if size == 0 {
            continue;
        }
        let address = int(element, 0);
        let source_stride = int(element, 4);
        let bytes = (count - 1).checked_mul(source_stride)?.checked_add(size)?;
        let source = guest_bytes(memory, address, bytes, 1)?;
        let size = size as usize;
        for (index, vertex) in vertices.chunks_exact_mut(stride as usize).enumerate() {
            let start = index * source_stride as usize;
            vertex[offset..offset + size].copy_from_slice(&source[start..start + size]);
        }
        offset += size;
    }
    Some(vertices)
}

pub(super) fn draw(
    ctx: &mut Context,
    this: u32,
    primitive: u32,
    fvf: u32,
    vertices: Vertices,
    count: u32,
    indices: Option<(u32, u32)>,
) -> DD {
    let devices = d3d_state().devices.borrow();
    let Some(device) = devices.get(&this) else {
        return DD::ERR_INVALIDPARAMS;
    };
    let Some(surface) = state().surf.borrow().get(&device.render_target).cloned() else {
        return DD::ERR_INVALIDPARAMS;
    };
    let (width, height) = {
        let surface = surface.borrow();
        (surface.width, surface.height)
    };
    if matches!(vertices, Vertices::Strided(_)) && fvf & 0x020 != 0 {
        // The D3D7 strided descriptor has no stream for a point-size field.
        return DD::ERR_UNSUPPORTED;
    }
    let stride = vertex_size(fvf);
    let Some(vertex_bytes) = vertices.read(&ctx.memory, count, fvf) else {
        return DD::ERR_INVALIDPARAMS;
    };
    let indices = if let Some((addr, count)) = indices {
        let Some(bytes) = guest_bytes(&ctx.memory, addr, count, 2) else {
            return DD::ERR_INVALIDPARAMS;
        };
        bytes
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]) as u32)
            .collect::<Vec<_>>()
    } else {
        (0..count).collect()
    };
    if indices.iter().any(|&index| index >= count) {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some((topology, primitives)) = primitive_indices(primitive, &indices) else {
        return DD::ERR_UNSUPPORTED;
    };
    if primitives.is_empty() {
        return DD::OK;
    }

    let rs = |key, default| device.render_states.get(&key).copied().unwrap_or(default);
    let ts = |key, default| {
        device
            .texture_stage_states
            .get(&(0, key))
            .copied()
            .unwrap_or(default)
    };
    let texture = device
        .textures
        .get(&0)
        .copied()
        .filter(|&address| address != 0 && ts(1, 4) != 1);
    let color_op = ts(1, 4);
    let texture_rgb = match color_op {
        2 if ts(2, 2) == 2 => 1, // SELECTARG1(TEXTURE)
        3 if ts(3, 1) == 2 => 1, // SELECTARG2(TEXTURE)
        7 => 8,                  // ADD
        _ => 0,                  // MODULATE
    };
    let mut flags = if texture.is_some() { texture_rgb } else { 0 };
    if texture.is_some() && ts(4, 2) == 4 {
        flags |= gpu::flags::MODULATE_ALPHA;
    } else if texture.is_some() && ts(4, 2) == 2 && ts(5, 2) == 2 {
        flags |= gpu::flags::TEXTURE_ALPHA;
    }
    if rs(15, 0) != 0 {
        flags |= gpu::flags::ALPHA_TEST | ((rs(25, 8) & 15) << gpu::flags::ALPHA_FUNC_SHIFT);
    }
    if rs(28, 0) != 0 {
        flags |= gpu::flags::FOG;
    }
    if rs(29, 0) != 0 {
        flags |= gpu::flags::SPECULAR;
    }
    let template = gpu::Vertex {
        flags,
        alpha_ref: (rs(24, 0) & 255) as f32 / 255.0,
        fog_color: argb(rs(34, 0))[..3].try_into().unwrap(),
        ..Default::default()
    };
    let texcoord = ts(11, 0) & 0xffff; // D3DTSS_TEXCOORDINDEX
    let lighting = lighting::Lighting::for_draw(device, fvf);
    let Ok(decoded) = vertex_bytes
        .chunks_exact(stride as usize)
        .map(|bytes| {
            decode_vertex(
                bytes,
                fvf,
                device,
                width,
                height,
                template,
                texcoord,
                lighting.as_ref(),
            )
            .ok_or(DD::ERR_UNSUPPORTED)
        })
        .collect::<Result<Vec<_>, _>>()
    else {
        return DD::ERR_UNSUPPORTED;
    };
    drop(vertex_bytes);
    let mut vertices = primitives
        .iter()
        .copied()
        .map(|index| decoded[index as usize])
        .collect::<Vec<_>>();
    let pipeline = gpu::PipelineKey {
        topology,
        blend: (rs(27, 0) != 0).then(|| (rs(19, 2) as u8, rs(20, 1) as u8)),
        depth_test: (rs(7, 1) != 0).then(|| rs(23, 4) as u8),
        depth_write: rs(7, 1) != 0 && rs(14, 1) != 0,
        color_write: true,
        cull: rs(22, 3) as u8,
    };
    let sampler = gpu::SamplerKey {
        linear_mag: ts(16, 1) == 2,
        linear_min: ts(17, 1) == 2,
        address_u: ts(13, 1) as u8,
        address_v: ts(14, 1) as u8,
    };
    with_target(&mut ctx.memory, device.render_target, |gpu, mem| {
        let mut texture_key = None;
        if let Some(address) = texture {
            if address == device.render_target {
                return Err(DD::ERR_INVALIDPARAMS);
            }
            if let Some(texture) = state().surf.borrow().get(&address) {
                let texture = texture.borrow();
                if texture.pixels.is_some() {
                    let key_range = texture.src_color_key.filter(|_| rs(41, 0) != 0);
                    let mut key = u64::from(address);
                    if key_range.is_some() {
                        key |= COLOR_KEY_VARIANT;
                        for vertex in &mut vertices {
                            vertex.flags |= gpu::flags::COLOR_KEY;
                        }
                    }
                    let uploaded = gpu.texture(
                        key,
                        texture.texture_generation(),
                        texture.width,
                        texture.height,
                        || {
                            let mut pixels = texture.to_rgba(mem, &texture.palette)?.into_owned();
                            if let Some(key_range) = key_range {
                                let source = guest_bytes(
                                    mem,
                                    texture.pixels?,
                                    texture.width * texture.height,
                                    texture.bytes_per_pixel,
                                )?;
                                for (rgba, raw) in pixels
                                    .chunks_exact_mut(4)
                                    .zip(source.chunks_exact(texture.bytes_per_pixel as usize))
                                {
                                    let mut value = [0; 4];
                                    value[..raw.len()].copy_from_slice(raw);
                                    if key_range.matches(u32::from_le_bytes(value)) {
                                        rgba[3] = 0;
                                    }
                                }
                            }
                            Some(pixels)
                        },
                    );
                    if !uploaded {
                        return Err(DD::ERR_UNSUPPORTED);
                    }
                    texture_key = Some(key);
                }
            }
        }
        gpu.draw(
            &vertices,
            &[gpu::Batch {
                pipeline,
                texture: texture_key,
                sampler,
                range: 0..vertices.len() as u32,
            }],
        );
        Ok(())
    })
}

fn guest_bytes<'a>(mem: &'a Memory, addr: u32, count: u32, stride: u32) -> Option<&'a [u8]> {
    if count == 0 {
        return Some(&[]);
    }
    let end = addr.checked_add(count.checked_mul(stride)?)?;
    if addr < 0x1000 {
        return None;
    }
    mem.bytes.get(addr as usize..end as usize)
}

fn primitive_indices(primitive: u32, indices: &[u32]) -> Option<(gpu::Topology, Cow<'_, [u32]>)> {
    use gpu::Topology::*;
    let (topology, vertices) = match primitive {
        1 => (Points, Cow::Borrowed(indices)),
        2 => (Lines, Cow::Borrowed(&indices[..indices.len() / 2 * 2])),
        3 => (
            Lines,
            Cow::Owned(indices.windows(2).flatten().copied().collect()),
        ),
        4 => (Triangles, Cow::Borrowed(&indices[..indices.len() / 3 * 3])),
        5 => {
            let triangles = indices.windows(3).enumerate().flat_map(|(i, triangle)| {
                let [a, b, c] = [triangle[0], triangle[1], triangle[2]];
                if i % 2 == 0 { [a, b, c] } else { [b, a, c] }
            });
            (Triangles, Cow::Owned(triangles.collect()))
        }
        6 => {
            let mut triangles = Vec::new();
            if let Some((&first, ring)) = indices.split_first() {
                for edge in ring.windows(2) {
                    triangles.extend([first, edge[0], edge[1]]);
                }
            }
            (Triangles, Cow::Owned(triangles))
        }
        _ => return None,
    };
    Some((topology, vertices))
}

fn int(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn float(bytes: &[u8], offset: usize) -> f32 {
    f32::from_bits(int(bytes, offset))
}

fn argb(color: u32) -> [f32; 4] {
    let [b, g, r, a] = color.to_le_bytes();
    [r, g, b, a].map(|channel| f32::from(channel) / 255.0)
}

fn decode_vertex(
    bytes: &[u8],
    fvf: u32,
    device: &Device,
    width: u32,
    height: u32,
    mut vertex: gpu::Vertex,
    texcoord: u32,
    lighting: Option<&lighting::Lighting>,
) -> Option<gpu::Vertex> {
    let (x, y, z) = (float(bytes, 0), float(bytes, 4), float(bytes, 8));
    let w = width as f32;
    let h = height as f32;
    let mut offset = match fvf & 0x400e {
        0x004 => {
            let clip_w = float(bytes, 12).recip();
            vertex.pos = [
                (2.0 * (x + 0.5) / w - 1.0) * clip_w,
                (1.0 - 2.0 * (y + 0.5) / h) * clip_w,
                z * clip_w,
                clip_w,
            ];
            16
        }
        0x002 => {
            let mut position = [x, y, z, 1.0];
            for transform in [1, 2, 3] {
                // WORLD, VIEW, PROJECTION
                if let Some(matrix) = device.transforms.get(&transform) {
                    position = std::array::from_fn(|col| {
                        (0..4)
                            .map(|row| position[row] * matrix[row * 4 + col])
                            .sum()
                    });
                }
            }
            if let Some(viewport) = device.viewport {
                let [x, y, z, clip_w] = position;
                let vw = viewport.dwWidth as f32;
                let vh = viewport.dwHeight as f32;
                position = [
                    x * vw / w + clip_w * ((2.0 * viewport.dwX as f32 + vw) / w - 1.0),
                    y * vh / h + clip_w * (1.0 - (2.0 * viewport.dwY as f32 + vh) / h),
                    z * (viewport.dvMaxZ - viewport.dvMinZ) + clip_w * viewport.dvMinZ,
                    clip_w,
                ];
            }
            vertex.pos = position;
            12
        }
        _ => return None,
    };
    let normal = (fvf & 0x10 != 0).then(|| {
        let normal = [
            float(bytes, offset),
            float(bytes, offset + 4),
            float(bytes, offset + 8),
        ];
        offset += 12;
        normal
    });
    if fvf & 0x20 != 0 {
        offset += 4;
    } // point size
    vertex.specular[3] = 1.0;
    vertex.color = if fvf & 0x40 != 0 {
        let color = argb(int(bytes, offset));
        offset += 4;
        color
    } else {
        [1.0; 4]
    };
    if fvf & 0x80 != 0 {
        vertex.specular = argb(int(bytes, offset));
        offset += 4;
    }
    if let (Some(lighting), Some(normal)) = (lighting, normal) {
        lighting.shade([x, y, z], normal, fvf, &mut vertex);
    }
    if texcoord < texcoord_count(fvf) {
        offset += (0..texcoord)
            .map(|index| texcoord_size(fvf, index) as usize)
            .sum::<usize>();
        vertex.uv[0] = float(bytes, offset);
        if texcoord_size(fvf, texcoord) >= 8 {
            vertex.uv[1] = float(bytes, offset + 4);
        }
    }
    Some(vertex)
}

pub(super) fn end_scene(ctx: &mut Context, device: &Device) {
    let surfaces = state().surf.borrow();
    if let Some(surface) = surfaces.get(&device.render_target) {
        let mut surface = surface.borrow_mut();
        if matches!(surface.target, Target::Window(_)) {
            sync_surface(&mut ctx.memory, &mut surface);
            surface.present(&mut ctx.memory);
        }
    }
}
