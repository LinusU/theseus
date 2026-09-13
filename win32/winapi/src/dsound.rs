//! DirectSound, backed by a software mixer.
//!
//! Apps expect many independent sound buffers playing at once, each with its
//! own format, rate, volume and pan, while the host gives us a single output
//! stream. So buffers here are just PCM in guest memory plus a playback
//! cursor, and [`pump`] mixes whatever is playing into the host stream.
//!
//! Nothing drives the mixer on its own: `pump` is called from the places the
//! app passes through anyway — the message pump, ddraw's presentation, and the
//! DirectSound calls that report playback progress. That last one matters:
//! a game that waits for a sound to finish by polling GetStatus never pumps
//! messages meanwhile, and would wait forever on playback that only advanced
//! when it moved on.

use std::{collections::HashMap, sync::Mutex};

use runtime::{Context, Memory};
use zerocopy::FromBytes;

use crate::{dllexport::win32flags, heap::Heap, kernel32, locked_state::LockedState};

/// Set THESEUS_DSOUND_WAV to a path to dump the mixed output there, for
/// checking what the mixer actually produced.
fn wav_debug_path() -> Option<String> {
    std::env::var("THESEUS_DSOUND_WAV").ok()
}

/// Host mix rate, in stereo i16.
const HOST_RATE: u32 = 44100;
/// Stereo frames produced per mixer chunk (~23ms).
const CHUNK_FRAMES: usize = 1024;
/// How far ahead of playback we keep the host queue, in stereo frames (~140ms).
/// Enough slack that playback never runs dry between pumps.
const TARGET_QUEUE_FRAMES: u32 = 6144;
/// Safety cap on chunks produced in a single pump, in case a buffer is
/// misconfigured and the queue never fills.
const MAX_CHUNKS_PER_PUMP: usize = 12;
/// Bytes per stereo i16 frame.
const HOST_FRAME_BYTES: u32 = 4;

const fn make_dserror(code: u32) -> u32 {
    (1 << 31) | (0x878 << 16) | code
}

const DS_OK: u32 = 0;

const WAVE_FORMAT_PCM: u16 = 1;
const DSERR_NODRIVER: u32 = make_dserror(120);
const DSERR_INVALIDPARAM: u32 = 0x80070057;
const DSERR_OUTOFMEMORY: u32 = 0x8007000e;
/// `E_NOINTERFACE` — QueryInterface's answer for an IID the object lacks.
const E_NOINTERFACE: u32 = 0x8000_4002;

const IID_IDIRECTSOUND: crate::ddraw::GUID = crate::ddraw::GUID::new(
    0x279a_fa83,
    0x4981,
    0x11ce,
    [0xa5, 0x21, 0x00, 0x20, 0xaf, 0x0b, 0xe5, 0x60],
);
const IID_IDIRECTSOUNDBUFFER: crate::ddraw::GUID = crate::ddraw::GUID::new(
    0x279a_fa85,
    0x4981,
    0x11ce,
    [0xa5, 0x21, 0x00, 0x20, 0xaf, 0x0b, 0xe5, 0x60],
);

/// Whether `addr..addr + bytes` is a range a guest may supply: outside the
/// null page and fully inside emulated memory.
fn usable_range(ctx: &Context, addr: u32, bytes: u32) -> bool {
    addr >= 0x1000
        && (addr as usize)
            .checked_add(bytes as usize)
            .is_some_and(|end| end <= ctx.memory.bytes.len())
}

/// Read a guest `T` from `addr`, or `None` when the range is null-page or
/// outside emulated memory.
fn guest_read<T: FromBytes>(ctx: &Context, addr: u32) -> Option<T> {
    if !usable_range(ctx, addr, std::mem::size_of::<T>() as u32) {
        return None;
    }
    <T>::read_from_prefix(ctx.memory.bytes.get(addr as usize..)?)
        .ok()
        .map(|(value, _)| value)
}

/// Write a `T` out-param; `false` when the guest pointer is unusable.
fn guest_write<T: zerocopy::IntoBytes + zerocopy::Immutable>(
    ctx: &mut Context,
    addr: u32,
    value: T,
) -> bool {
    if !usable_range(ctx, addr, std::mem::size_of::<T>() as u32) {
        return false;
    }
    ctx.memory.write(addr, value);
    true
}

/// DSBVOLUME/DSBPAN are in hundredths of a decibel of attenuation, with 0 as
/// full volume and -10000 as silence.
const DSBVOLUME_MIN: i32 = -10000;

/// Convert an attenuation in hundredths of a decibel to an amplitude factor.
fn gain(hundredths_db: i32) -> f32 {
    if hundredths_db <= DSBVOLUME_MIN {
        return 0.0;
    }
    10f32.powf(hundredths_db as f32 / 2000.0)
}

#[derive(Clone, Copy)]
struct WaveFormat {
    channels: u32,
    bits: u32,
    rate: u32,
}

impl Default for WaveFormat {
    fn default() -> Self {
        WaveFormat {
            channels: 2,
            bits: 16,
            rate: 44100,
        }
    }
}

impl WaveFormat {
    fn from_wave(fmt: &WAVEFORMATEX) -> Self {
        WaveFormat {
            channels: fmt.nChannels.max(1) as u32,
            bits: if fmt.wBitsPerSample == 0 {
                8
            } else {
                fmt.wBitsPerSample as u32
            },
            rate: fmt.nSamplesPerSec.max(1),
        }
    }

    fn frame_bytes(&self) -> u32 {
        self.channels * (self.bits / 8).max(1)
    }
}

struct Buffer {
    /// COM reference count, so a balanced AddRef/Release doesn't free a buffer
    /// the app is still playing.
    refs: u32,
    /// PCM data in guest memory. Zero for the primary buffer, which holds no
    /// samples of its own.
    addr: u32,
    size: u32,
    format: WaveFormat,
    primary: bool,
    caps_flags: DSBCAPS_FLAGS,
    playing: bool,
    looping: bool,
    /// Playback position in source frames; fractional so resampling works.
    cursor: f64,
    volume: i32,
    pan: i32,
}

impl Buffer {
    fn frame_count(&self) -> f64 {
        (self.size / self.format.frame_bytes()) as f64
    }

    /// Per-channel amplitude, combining volume and pan.
    fn gains(&self) -> (f32, f32) {
        let volume = gain(self.volume);
        // Panning attenuates the channel you're panning away from.
        let left = if self.pan > 0 { gain(-self.pan) } else { 1.0 };
        let right = if self.pan < 0 { gain(self.pan) } else { 1.0 };
        (volume * left, volume * right)
    }

    /// The sample pair of one whole frame, in i16 scale.
    fn frame_at(&self, mem: &Memory, index: u32) -> (i32, i32) {
        let base = self.addr + index * self.format.frame_bytes();
        let stereo = self.format.channels >= 2;
        if self.format.bits >= 16 {
            let left = mem.read::<i16>(base) as i32;
            let right = if stereo {
                mem.read::<i16>(base + 2) as i32
            } else {
                left
            };
            (left, right)
        } else {
            // 8-bit PCM is unsigned, centered on 128. Out-of-range or
            // overflowed frames fall back to 128 (silence) instead of the
            // dummy byte or wrapped low address.
            let read = |addr: u32| mem.bytes.get(addr as usize).copied().unwrap_or(128);
            let left = (read(base) as i32 - 128) << 8;
            let right = if stereo {
                let right_base = base.checked_add(1);
                (right_base
                    .and_then(|a| mem.bytes.get(a as usize))
                    .copied()
                    .unwrap_or(128) as i32
                    - 128)
                    << 8
            } else {
                left
            };
            (left, right)
        }
    }

    /// The sample pair at the current cursor, in i16 scale, interpolated
    /// between the frames it falls between.
    ///
    /// These sounds are recorded at 11 or 22 kHz and play out at 44.1, so most
    /// output samples land between two source frames. Repeating the nearer one
    /// instead — the obvious thing — turns each source sample into a little
    /// staircase, and those steps are audible as a gritty edge on every sound.
    fn sample(&self, mem: &Memory) -> (f32, f32) {
        let index = self.cursor.floor();
        let frac = (self.cursor - index) as f32;
        let current = self.frame_at(mem, index as u32);
        let next_index = index + 1.0;
        let next = if next_index < self.frame_count() {
            self.frame_at(mem, next_index as u32)
        } else if self.looping {
            // The frame after the last is the first one again.
            self.frame_at(mem, 0)
        } else {
            // A one-shot ends here; hold rather than interpolate into
            // whatever memory follows the buffer.
            current
        };
        let blend = |a: i32, b: i32| a as f32 + (b - a) as f32 * frac;
        (blend(current.0, next.0), blend(current.1, next.1))
    }
}

struct State {
    /// IDirectSound interface pointers -> COM reference count.
    objects: HashMap<u32, u32>,
    buffers: HashMap<u32, Buffer>,
    stream: Option<host::AudioStream>,
    /// Heap holding the buffers' PCM data.
    heap: Option<Heap>,
    write: Option<WavWrite>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
type Lock = LockedState<State>;

fn lock() -> Lock {
    LockedState::from(&STATE)
}

fn init() {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if state.is_none() {
        *state = Some(State {
            objects: HashMap::default(),
            buffers: HashMap::default(),
            stream: None,
            heap: None,
            write: wav_debug_path().and_then(|path| WavWrite::new(&path)),
        });
    }
}

impl State {
    fn heap(&mut self, memory_size: u32) -> Option<&mut Heap> {
        if self.heap.is_none() {
            // Games allocate a buffer per sound instance and are lax about
            // releasing them, so leave plenty of room.
            const HEAP_SIZE: u32 = 64 << 20;
            let addr = kernel32::lock().mappings.try_alloc(
                "dsound buffers".into(),
                HEAP_SIZE,
                memory_size,
            )?;
            self.heap = Some(Heap::new(addr, HEAP_SIZE));
        }
        self.heap.as_mut()
    }

    fn stream(&mut self) -> &host::AudioStream {
        self.stream.get_or_insert_with(|| {
            let stream = host::host().create_audio_stream(host::AudioSpec {
                sample_rate: HOST_RATE,
                channels: 2,
            });
            stream.resume();
            stream
        })
    }

    /// Mix one chunk of every playing buffer and hand it to the host.
    fn mix_chunk(&mut self, mem: &Memory) {
        let mut mixed = [(0f32, 0f32); CHUNK_FRAMES];
        for buffer in self.buffers.values_mut() {
            if !buffer.playing || buffer.primary || buffer.size == 0 {
                continue;
            }
            let frames = buffer.frame_count();
            let step = buffer.format.rate as f64 / HOST_RATE as f64;
            let (left_gain, right_gain) = buffer.gains();
            for slot in mixed.iter_mut() {
                if buffer.cursor >= frames {
                    if !buffer.looping {
                        // Reaching the end stops playback and rewinds, so
                        // playing the same sound again starts it over rather
                        // than replaying the silence past its end.
                        buffer.playing = false;
                        buffer.cursor = 0.0;
                        break;
                    }
                    buffer.cursor %= frames;
                }
                let (left, right) = buffer.sample(mem);
                slot.0 += left * left_gain;
                slot.1 += right * right_gain;
                buffer.cursor += step;
            }
        }

        crate::dmusic::mix_frames(&mut mixed);

        let mut bytes = Vec::with_capacity(CHUNK_FRAMES * HOST_FRAME_BYTES as usize);
        for (left, right) in mixed {
            for sample in [left, right] {
                let sample = sample.clamp(i16::MIN as f32, i16::MAX as f32) as i16;
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
        }
        if let Some(write) = self.write.as_mut() {
            write.write(&bytes);
        }
        self.stream().put_data(&bytes);
    }
}

/// Top the host's output queue up to [`TARGET_QUEUE_FRAMES`].
///
/// Cheap and safe to call as often as you like: with a full queue it does
/// nothing, and with no sound buffers it returns immediately.
pub fn pump(ctx: &mut Context) {
    let Ok(state) = STATE.lock() else { return };
    let idle = match state.as_ref() {
        Some(state) => state.buffers.is_empty(),
        None => true,
    };
    drop(state);
    if idle {
        return;
    }

    let mut state = lock();
    if !state.stream().is_open() && state.write.is_none() {
        // No audio device and no wav debug capture: mixing would just burn
        // cpu, since the queue below never fills.
        return;
    }
    for _ in 0..MAX_CHUNKS_PER_PUMP {
        // With a wav capture but no device the queue never drains — mix a
        // bounded number of chunks per pump so capture keeps pace.
        if state.stream().is_open()
            && state.stream().queued_bytes() >= TARGET_QUEUE_FRAMES * HOST_FRAME_BYTES
        {
            break;
        }
        state.mix_chunk(&ctx.memory);
    }
}

/// GUID of the one emulated output device, as enumerated after the primary
/// driver. Any fixed value works; it only has to round-trip through the
/// app's device list back into DirectSoundCreate.
const DEVICE_GUID: [u8; 16] = [
    0x10, 0x2a, 0x3e, 0x7f, 0x5c, 0x91, 0x4b, 0x40, 0x9a, 0x1e, 0x54, 0x68, 0x65, 0x73, 0x65, 0x75,
];

/// Whether `lpGuid` selects a device we have: null, the null GUID, or the
/// emulated device's GUID all mean the default output.
fn is_known_device(ctx: &Context, lpGuid: u32) -> bool {
    if lpGuid == 0 {
        return true;
    }
    let Some(guid) = ctx
        .memory
        .bytes
        .get(lpGuid as usize..)
        .and_then(|b| b.get(..16))
    else {
        return false;
    };
    lpGuid >= 0x1000 && (guid == DEVICE_GUID || guid.iter().all(|&b| b == 0))
}

#[win32_derive::dllexport]
pub fn DirectSoundCreate(ctx: &mut Context, lpGuid: u32, ppDS: u32, pUnkOuter: u32) -> u32 {
    if !is_known_device(ctx, lpGuid) {
        return DSERR_NODRIVER;
    }
    if pUnkOuter != 0 {
        return DSERR_INVALIDPARAM; // COM aggregation is unsupported
    }
    if !usable_range(ctx, ppDS, 4) {
        return DSERR_INVALIDPARAM;
    }

    init();

    let mut kernel32 = kernel32::lock();
    let Some(addr) = IDirectSound::new(ctx, &mut kernel32.process_heap) else {
        return DSERR_OUTOFMEMORY;
    };
    drop(kernel32);
    ctx.memory.write(ppDS, addr);
    lock().objects.insert(addr, 1);
    DS_OK
}

#[win32_derive::dllexport]
pub fn ordinal1(ctx: &mut Context, lpGuid: u32, ppDS: u32, pUnkOuter: u32) -> u32 {
    DirectSoundCreate(ctx, lpGuid, ppDS, pUnkOuter)
}

#[win32_derive::dllexport]
pub fn ordinal2(ctx: &mut Context, lpCallback: u32, lpContext: u32) -> u32 {
    DirectSoundEnumerateA(ctx, lpCallback, lpContext)
}

#[win32_derive::dllexport]
pub fn DirectSoundEnumerateA(ctx: &mut Context, lpCallback: u32, lpContext: u32) -> u32 {
    // A null-page callback would dispatch to a missing block and halt.
    if lpCallback < 0x1000 {
        return DSERR_INVALIDPARAM;
    }
    let Some(desc) = crate::ddraw::alloc_string(ctx, "Primary Sound Driver\0") else {
        return DSERR_OUTOFMEMORY;
    };
    let Some(module) = crate::ddraw::alloc_string(ctx, "dsound.dll\0") else {
        kernel32::lock().process_heap.free(&mut ctx.memory, desc);
        return DSERR_OUTOFMEMORY;
    };
    let callback = ctx.indirect(lpCallback);
    // LPDSENUMCALLBACKA is (GUID*, desc, module, context); the primary
    // sound driver's GUID is NULL. The strings only have to outlive the
    // callback, so they are freed once it returns.
    ctx.call32_x86(callback, vec![0, desc, module, lpContext]);
    let keep_going = ctx.cpu.regs.eax != 0;
    let kernel32 = kernel32::lock();
    kernel32.process_heap.free(&mut ctx.memory, desc);
    kernel32.process_heap.free(&mut ctx.memory, module);
    drop(kernel32);
    if !keep_going {
        return DS_OK;
    }

    // Windows follows the primary driver with every real device under its
    // own GUID. Apps commonly rate or select only from those named entries
    // (Midtown Madness 2 never opened DirectSound at all with a list that
    // held just the primary), so enumerate one emulated device too.
    let Some(guid) = kernel32::lock().process_heap.try_alloc(&mut ctx.memory, 16) else {
        return DSERR_OUTOFMEMORY;
    };
    if let Some(dst) = ctx
        .memory
        .bytes
        .get_mut(guid as usize..)
        .and_then(|b| b.get_mut(..16))
    {
        dst.copy_from_slice(&DEVICE_GUID);
    }
    let Some(desc) = crate::ddraw::alloc_string(ctx, "Theseus Audio Device\0") else {
        kernel32::lock().process_heap.free(&mut ctx.memory, guid);
        return DSERR_OUTOFMEMORY;
    };
    let Some(module) = crate::ddraw::alloc_string(ctx, "dsound.dll\0") else {
        let kernel32 = kernel32::lock();
        kernel32.process_heap.free(&mut ctx.memory, guid);
        kernel32.process_heap.free(&mut ctx.memory, desc);
        return DSERR_OUTOFMEMORY;
    };
    ctx.call32_x86(callback, vec![guid, desc, module, lpContext]);
    let kernel32 = kernel32::lock();
    kernel32.process_heap.free(&mut ctx.memory, guid);
    kernel32.process_heap.free(&mut ctx.memory, desc);
    kernel32.process_heap.free(&mut ctx.memory, module);
    DS_OK
}

pub mod IDirectSound {
    use super::*;

    pub const VTABLE_ENTRIES: [&str; 11] = [
        "QueryInterface",
        "AddRef",
        "Release",
        "CreateSoundBuffer",
        "GetCaps",
        "DuplicateSoundBuffer",
        "SetCooperativeLevel",
        "Compact",
        "GetSpeakerConfig",
        "SetSpeakerConfig",
        "Initialize",
    ];

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if !usable_range(ctx, ppv, 4) {
            return DSERR_INVALIDPARAM;
        }
        let Some(iid) = guest_read::<crate::ddraw::GUID>(ctx, riid) else {
            return DSERR_INVALIDPARAM;
        };
        if iid == crate::dplayx::IID_IUnknown
            || iid == crate::dplayx::IID_NullUnknown
            || iid == IID_IDIRECTSOUND
        {
            ctx.memory.write::<u32>(ppv, this);
            // QueryInterface AddRefs the returned interface pointer.
            init();
            if let Some(refs) = lock().objects.get_mut(&this) {
                *refs += 1;
            }
            return DS_OK;
        }
        ctx.memory.write::<u32>(ppv, 0);
        E_NOINTERFACE
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        init();
        let mut state = lock();
        match state.objects.get_mut(&this) {
            Some(refs) => {
                *refs += 1;
                *refs
            }
            None => 0,
        }
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        init();
        let mut state = lock();
        let Some(refs) = state.objects.get_mut(&this) else {
            return 0;
        };
        *refs = refs.saturating_sub(1);
        let remaining = *refs;
        if remaining > 0 {
            return remaining;
        }
        state.objects.remove(&this);
        drop(state);
        kernel32::lock().process_heap.free(&mut ctx.memory, this);
        0
    }

    #[win32_derive::dllexport]
    pub fn CreateSoundBuffer(
        ctx: &mut Context,
        _this: u32,
        lpcDSBufferDesc: u32,
        lplpDirectSoundBuffer: u32,
        pUnkOuter: u32,
    ) -> u32 {
        if pUnkOuter != 0 {
            return DSERR_INVALIDPARAM; // COM aggregation is unsupported
        }
        if !usable_range(ctx, lplpDirectSoundBuffer, 4) {
            return DSERR_INVALIDPARAM;
        }
        let Some(desc) = guest_read::<DSBUFFERDESC>(ctx, lpcDSBufferDesc) else {
            return DSERR_INVALIDPARAM;
        };

        let primary = desc.dwFlags.contains(DSBCAPS_FLAGS::PRIMARYBUFFER);
        let format = if desc.lpwfxFormat != 0 {
            let Some(fmt) = guest_read::<WAVEFORMATEX>(ctx, desc.lpwfxFormat) else {
                return DSERR_INVALIDPARAM;
            };
            if fmt.wFormatTag != WAVE_FORMAT_PCM {
                let tag = fmt.wFormatTag; // packed: copy before formatting
                log::warn!("dsound: non-PCM format {tag}");
            }
            WaveFormat::from_wave(&fmt)
        } else {
            WaveFormat::default()
        };

        // The primary buffer describes the output mix rather than holding
        // samples, so it gets no memory of its own. dwBufferBytes is guest
        // data, so report out-of-memory instead of panicking on a size the
        // shared buffer heap cannot satisfy.
        let (data, size) = {
            let mut state = lock();
            if primary {
                (0, 0)
            } else {
                let size = desc.dwBufferBytes;
                let memory_size = ctx.memory.bytes.len() as u32;
                let Some(heap) = state.heap(memory_size) else {
                    return DSERR_OUTOFMEMORY;
                };
                match heap.try_alloc(&mut ctx.memory, size) {
                    Some(addr) => (addr, size),
                    None => return DSERR_OUTOFMEMORY,
                }
            }
        };

        let mut kernel32 = kernel32::lock();
        let Some(addr) = IDirectSoundBuffer::new(ctx, &mut kernel32.process_heap) else {
            return DSERR_OUTOFMEMORY;
        };
        drop(kernel32);

        let mut state = lock();
        state.buffers.insert(
            addr,
            Buffer {
                refs: 1,
                addr: data,
                size,
                format,
                primary,
                caps_flags: desc.dwFlags,
                playing: false,
                looping: false,
                cursor: 0.0,
                volume: 0,
                pan: 0,
            },
        );
        drop(state);

        ctx.memory.write(lplpDirectSoundBuffer, addr);
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, _this: u32, lpDSCaps: u32) -> u32 {
        if !usable_range(ctx, lpDSCaps, 4) {
            return DSERR_INVALIDPARAM;
        }
        // DSCAPS: dwSize, dwFlags, then a long run of counters. Report a
        // software-only device with generous limits and zero everything else.
        const DSCAPS_PRIMARYSTEREO: u32 = 0x0000_0002;
        const DSCAPS_PRIMARY16BIT: u32 = 0x0000_0008;
        const DSCAPS_CONTINUOUSRATE: u32 = 0x0000_0010;
        let size = ctx.memory.read::<u32>(lpDSCaps);
        if size < 4 || !usable_range(ctx, lpDSCaps, size) {
            return DSERR_INVALIDPARAM;
        }
        if let Some(rest) = ctx
            .memory
            .bytes
            .get_mut(lpDSCaps as usize + 4..)
            .and_then(|b| b.get_mut(..(size as usize).saturating_sub(4)))
        {
            rest.fill(0);
        }
        // Fields past the caller's declared dwSize are left alone; writing
        // them unconditionally could run past the validated range.
        if size >= 8 {
            ctx.memory.write::<u32>(
                lpDSCaps + 4,
                DSCAPS_PRIMARYSTEREO | DSCAPS_PRIMARY16BIT | DSCAPS_CONTINUOUSRATE,
            );
        }
        if size >= 12 {
            ctx.memory.write::<u32>(lpDSCaps + 8, 100); // dwMinSecondarySampleRate
        }
        if size >= 16 {
            ctx.memory.write::<u32>(lpDSCaps + 12, 100000); // dwMaxSecondarySampleRate
        }
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn DuplicateSoundBuffer(
        ctx: &mut Context,
        _this: u32,
        pDSBufferOriginal: u32,
        ppDSBufferDuplicate: u32,
    ) -> u32 {
        if !usable_range(ctx, ppDSBufferDuplicate, 4) {
            return DSERR_INVALIDPARAM;
        }
        let mut kernel32 = kernel32::lock();
        let Some(addr) = IDirectSoundBuffer::new(ctx, &mut kernel32.process_heap) else {
            return DSERR_OUTOFMEMORY;
        };
        drop(kernel32);

        let mut state = lock();
        let Some(original) = state.buffers.get(&pDSBufferOriginal) else {
            return DSERR_INVALIDPARAM;
        };
        // A duplicate shares the original's samples but plays independently.
        let duplicate = Buffer {
            refs: 1,
            addr: original.addr,
            size: original.size,
            format: original.format,
            primary: original.primary,
            caps_flags: original.caps_flags,
            playing: false,
            looping: false,
            cursor: 0.0,
            volume: original.volume,
            pan: original.pan,
        };
        state.buffers.insert(addr, duplicate);
        drop(state);

        ctx.memory.write(ppDSBufferDuplicate, addr);
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn SetCooperativeLevel(_ctx: &mut Context, _this: u32, _hwnd: u32, _dwLevel: u32) -> u32 {
        // We always have exclusive use of the host's audio output.
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn Compact(_ctx: &mut Context, _this: u32) -> u32 {
        DS_OK // nothing to defragment
    }

    #[win32_derive::dllexport]
    pub fn GetSpeakerConfig(ctx: &mut Context, _this: u32, lpdwSpeakerConfig: u32) -> u32 {
        const DSSPEAKER_STEREO: u32 = 2;
        if lpdwSpeakerConfig != 0 && !guest_write(ctx, lpdwSpeakerConfig, DSSPEAKER_STEREO) {
            return DSERR_INVALIDPARAM;
        }
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn SetSpeakerConfig(_ctx: &mut Context, _this: u32, _dwSpeakerConfig: u32) -> u32 {
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, _this: u32, _lpGuid: u32) -> u32 {
        DS_OK
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context, heap: &mut Heap) -> Option<u32> {
        let addr = heap.try_alloc(&mut ctx.memory, 4)?;
        ctx.memory.write(addr, unsafe { VTABLE });
        Some(addr)
    }
}

pub mod IDirectSoundBuffer {
    use super::*;

    pub const VTABLE_ENTRIES: [&str; 21] = [
        "QueryInterface",
        "AddRef",
        "Release",
        "GetCaps",
        "GetCurrentPosition",
        "GetFormat",
        "GetVolume",
        "GetPan",
        "GetFrequency",
        "GetStatus",
        "Initialize",
        "Lock",
        "Play",
        "SetCurrentPosition",
        "SetFormat",
        "SetVolume",
        "SetPan",
        "SetFrequency",
        "Stop",
        "Unlock",
        "Restore",
    ];

    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if !usable_range(ctx, ppv, 4) {
            return DSERR_INVALIDPARAM;
        }
        let Some(iid) = guest_read::<crate::ddraw::GUID>(ctx, riid) else {
            return DSERR_INVALIDPARAM;
        };
        if iid == crate::dplayx::IID_IUnknown
            || iid == crate::dplayx::IID_NullUnknown
            || iid == IID_IDIRECTSOUNDBUFFER
        {
            ctx.memory.write::<u32>(ppv, this);
            // QueryInterface AddRefs the returned interface pointer.
            init();
            if let Some(buffer) = lock().buffers.get_mut(&this) {
                buffer.refs += 1;
            }
            return DS_OK;
        }
        ctx.memory.write::<u32>(ppv, 0);
        E_NOINTERFACE
    }

    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        let mut state = lock();
        match state.buffers.get_mut(&this) {
            Some(buffer) => {
                buffer.refs += 1;
                buffer.refs
            }
            None => 0,
        }
    }

    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let mut state = lock();
        if let Some(buffer) = state.buffers.get_mut(&this) {
            buffer.refs = buffer.refs.saturating_sub(1);
            if buffer.refs > 0 {
                return buffer.refs;
            }
        }
        if let Some(buffer) = state.buffers.remove(&this) {
            // Duplicates share their original's samples, so only free memory
            // that no surviving buffer still points at.
            let shared = state
                .buffers
                .values()
                .any(|other| other.addr == buffer.addr);
            if buffer.addr != 0 && !shared {
                let memory_size = ctx.memory.bytes.len() as u32;
                if let Some(heap) = state.heap(memory_size) {
                    heap.free(&mut ctx.memory, buffer.addr);
                }
            }
        }
        0
    }

    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpDSBufferCaps: u32) -> u32 {
        let state = lock();
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };
        let (flags, size) = (buffer.caps_flags, buffer.size);
        drop(state);
        if !usable_range(ctx, lpDSBufferCaps, 4) {
            return DSERR_INVALIDPARAM;
        }
        // dwSize is the caller's, and it tells us how much it expects back.
        let dwSize = ctx.memory.read::<u32>(lpDSBufferCaps);
        if (dwSize as usize) < std::mem::size_of::<DSBCAPS>()
            || !usable_range(ctx, lpDSBufferCaps, dwSize)
        {
            return DSERR_INVALIDPARAM;
        }
        ctx.memory.write(
            lpDSBufferCaps,
            DSBCAPS {
                dwSize,
                dwFlags: flags,
                dwBufferBytes: size,
                dwUnlockTransferRate: 0,
                dwPlayCpuOverhead: 0,
            },
        );
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn GetCurrentPosition(
        ctx: &mut Context,
        this: u32,
        pdwCurrentPlayCursor: u32,
        pdwCurrentWriteCursor: u32,
    ) -> u32 {
        // Asking where playback is has to move it along first, or an app that
        // polls in a tight loop would never see it advance.
        pump(ctx);
        let state = lock();
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };
        let frame_bytes = buffer.format.frame_bytes();
        let size = buffer.size;
        let play = ((buffer.cursor as u32).saturating_mul(frame_bytes)).min(size.saturating_sub(1));
        drop(state);

        if pdwCurrentPlayCursor != 0 && !guest_write(ctx, pdwCurrentPlayCursor, play) {
            return DSERR_INVALIDPARAM;
        }
        if pdwCurrentWriteCursor != 0 {
            // Real hardware keeps the write cursor a little ahead of playback,
            // wrapping like the play cursor does.
            let write = if size > 0 {
                (play + frame_bytes) % size
            } else {
                0
            };
            if !guest_write(ctx, pdwCurrentWriteCursor, write) {
                return DSERR_INVALIDPARAM;
            }
        }
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn GetFormat(
        ctx: &mut Context,
        this: u32,
        lpwfxFormat: u32,
        dwSizeAllocated: u32,
        lpdwSizeWritten: u32,
    ) -> u32 {
        let state = lock();
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };
        let format = buffer.format;
        drop(state);

        let size = std::mem::size_of::<WAVEFORMATEX>() as u32;
        if lpwfxFormat != 0 {
            if dwSizeAllocated < size || !usable_range(ctx, lpwfxFormat, size) {
                return DSERR_INVALIDPARAM;
            }
            let block_align = format.frame_bytes() as u16;
            ctx.memory.write(
                lpwfxFormat,
                WAVEFORMATEX {
                    wFormatTag: WAVE_FORMAT_PCM,
                    nChannels: format.channels as u16,
                    nSamplesPerSec: format.rate,
                    // The guest picks the rate; saturate rather than wrap a
                    // bogus nAvgBytesPerSec.
                    nAvgBytesPerSec: format.rate.saturating_mul(block_align as u32),
                    nBlockAlign: block_align,
                    wBitsPerSample: format.bits as u16,
                    cbSize: 0,
                },
            );
        }
        if lpdwSizeWritten != 0 && !guest_write(ctx, lpdwSizeWritten, size) {
            return DSERR_INVALIDPARAM;
        }
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn GetVolume(ctx: &mut Context, this: u32, lplVolume: u32) -> u32 {
        let state = lock();
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };
        let volume = buffer.volume;
        drop(state);
        if !guest_write(ctx, lplVolume, volume) {
            return DSERR_INVALIDPARAM;
        }
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn GetPan(ctx: &mut Context, this: u32, lplPan: u32) -> u32 {
        let state = lock();
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };
        let pan = buffer.pan;
        drop(state);
        if !guest_write(ctx, lplPan, pan) {
            return DSERR_INVALIDPARAM;
        }
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn GetFrequency(ctx: &mut Context, this: u32, lpdwFrequency: u32) -> u32 {
        let state = lock();
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };
        let rate = buffer.format.rate;
        drop(state);
        if !guest_write(ctx, lpdwFrequency, rate) {
            return DSERR_INVALIDPARAM;
        }
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn GetStatus(ctx: &mut Context, this: u32, lpdwStatus: u32) -> u32 {
        const DSBSTATUS_PLAYING: u32 = 0x0001;
        const DSBSTATUS_LOOPING: u32 = 0x0004;
        // Games wait for a sound to finish by polling this, without pumping
        // messages meanwhile. Mixing here is what lets that wait end: otherwise
        // the app waits for playback that only advances when the app moves on.
        pump(ctx);
        let state = lock();
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };
        let mut status = 0;
        if buffer.playing {
            status |= DSBSTATUS_PLAYING;
            if buffer.looping {
                status |= DSBSTATUS_LOOPING;
            }
        }
        drop(state);
        if !guest_write(ctx, lpdwStatus, status) {
            return DSERR_INVALIDPARAM;
        }
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn Initialize(
        _ctx: &mut Context,
        _this: u32,
        _lpDirectSound: u32,
        _lpcDSBufferDesc: u32,
    ) -> u32 {
        DS_OK
    }

    /// Hand out a pointer straight into the buffer's memory. The app writes
    /// samples there and the mixer reads them from the same place, so Unlock
    /// has nothing to copy back.
    #[win32_derive::dllexport]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        dwOffset: u32,
        dwBytes: u32,
        ppvAudioPtr1: u32,
        pdwAudioBytes1: u32,
        ppvAudioPtr2: u32,
        pdwAudioBytes2: u32,
        dwFlags: DSBLOCK,
    ) -> u32 {
        let state = lock();
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };

        let (offset, len, len2) = if dwFlags.contains(DSBLOCK::ENTIREBUFFER) {
            (0, buffer.size, 0)
        } else {
            if buffer.size == 0 || dwBytes > buffer.size {
                return DSERR_INVALIDPARAM;
            }
            let offset = if dwFlags.contains(DSBLOCK::FROMWRITECURSOR) {
                // The write cursor runs a frame ahead of playback, wrapping
                // like GetCurrentPosition reports it.
                let frame = buffer.format.frame_bytes();
                let play = (buffer.cursor as u32)
                    .saturating_mul(frame)
                    .min(buffer.size - 1);
                (play + frame) % buffer.size
            } else {
                dwOffset
            };
            if offset >= buffer.size {
                return DSERR_INVALIDPARAM;
            }
            // A region that crosses the end of the buffer wraps around to the
            // start, split across the two pointer pairs.
            let len = dwBytes.min(buffer.size - offset);
            (offset, len, dwBytes - len)
        };
        // Some callers rely on getting null back for an empty region.
        let addr = if len == 0 { 0 } else { buffer.addr + offset };
        let addr2 = if len2 == 0 { 0 } else { buffer.addr };
        drop(state);

        if !guest_write(ctx, ppvAudioPtr1, addr) || !guest_write(ctx, pdwAudioBytes1, len) {
            return DSERR_INVALIDPARAM;
        }
        if ppvAudioPtr2 != 0 && !guest_write(ctx, ppvAudioPtr2, addr2) {
            return DSERR_INVALIDPARAM;
        }
        if pdwAudioBytes2 != 0 && !guest_write(ctx, pdwAudioBytes2, len2) {
            return DSERR_INVALIDPARAM;
        }
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn Unlock(
        _ctx: &mut Context,
        _this: u32,
        _pvAudioPtr1: u32,
        _dwAudioBytes1: u32,
        _pvAudioPtr2: u32,
        _dwAudioBytes2: u32,
    ) -> u32 {
        // Lock exposed the buffer's real memory, so the app's writes are
        // already visible to the mixer.
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn Play(
        _ctx: &mut Context,
        this: u32,
        _dwReserved1: u32,
        _dwPriority: u32,
        dwFlags: u32,
    ) -> u32 {
        const DSBPLAY_LOOPING: u32 = 0x0001;
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        // Play resumes from wherever the cursor was left, which is the start
        // for a fresh buffer and where Stop left off otherwise. A buffer
        // stopped exactly at its end has nothing left to resume, so start it
        // over instead of playing nothing.
        buffer.playing = true;
        buffer.looping = dwFlags & DSBPLAY_LOOPING != 0;
        if buffer.cursor >= buffer.frame_count() {
            buffer.cursor = 0.0;
        }
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn Stop(_ctx: &mut Context, this: u32) -> u32 {
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        // Stop leaves the cursor alone; a later Play resumes from here.
        buffer.playing = false;
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn SetCurrentPosition(_ctx: &mut Context, this: u32, dwNewPosition: u32) -> u32 {
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        let frames = buffer.frame_count();
        let cursor = (dwNewPosition / buffer.format.frame_bytes()) as f64;
        // Clamped: a position past the end would sample outside the buffer.
        buffer.cursor = if frames > 0.0 { cursor % frames } else { 0.0 };
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn SetFormat(ctx: &mut Context, this: u32, pcfxFormat: u32) -> u32 {
        let Some(fmt) = guest_read::<WAVEFORMATEX>(ctx, pcfxFormat) else {
            return DSERR_INVALIDPARAM;
        };
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        // Only the primary buffer's format is settable, and since we always mix
        // to the host's own format, recording it is all we need to do.
        buffer.format = WaveFormat::from_wave(&fmt);
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn SetVolume(_ctx: &mut Context, this: u32, lVolume: i32) -> u32 {
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        buffer.volume = lVolume.clamp(DSBVOLUME_MIN, 0);
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn SetPan(_ctx: &mut Context, this: u32, lPan: i32) -> u32 {
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        buffer.pan = lPan.clamp(DSBVOLUME_MIN, -DSBVOLUME_MIN);
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn SetFrequency(_ctx: &mut Context, this: u32, dwFrequency: u32) -> u32 {
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        // Zero means "back to the buffer's original rate", which for us is the
        // rate it was created with; we only ever change it from here.
        if dwFrequency != 0 {
            buffer.format.rate = dwFrequency;
        }
        DS_OK
    }

    #[win32_derive::dllexport]
    pub fn Restore(_ctx: &mut Context, _this: u32) -> u32 {
        // Buffers live in our own memory and are never lost.
        DS_OK
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context, heap: &mut Heap) -> Option<u32> {
        let addr = heap.try_alloc(&mut ctx.memory, 4)?;
        ctx.memory.write(addr, unsafe { VTABLE });
        Some(addr)
    }
}

win32flags! {
    pub struct DSBCAPS_FLAGS {
        const PRIMARYBUFFER       = 0x00000001;
        const STATIC              = 0x00000002;
        const LOCHARDWARE         = 0x00000004;
        const LOCSOFTWARE         = 0x00000008;
        const CTRL3D              = 0x00000010;
        const CTRLFREQUENCY       = 0x00000020;
        const CTRLPAN             = 0x00000040;
        const CTRLVOLUME          = 0x00000080;
        const CTRLPOSITIONNOTIFY  = 0x00000100;
        const CTRLFX              = 0x00000200;
        const STICKYFOCUS         = 0x00004000;
        const GLOBALFOCUS         = 0x00008000;
        const GETCURRENTPOSITION2 = 0x00010000;
        const MUTE3DATMAXDISTANCE = 0x00020000;
        const LOCDEFER            = 0x00040000;
    }
}

win32flags! {
    pub struct DSBLOCK {
        const FROMWRITECURSOR = 0x00000001;
        const ENTIREBUFFER    = 0x00000002;
    }
}

#[derive(
    Debug, zerocopy::FromBytes, zerocopy::Immutable, zerocopy::KnownLayout, zerocopy::IntoBytes,
)]
#[repr(C)]
pub struct DSBUFFERDESC {
    pub dwSize: u32,
    pub dwFlags: DSBCAPS_FLAGS,
    pub dwBufferBytes: u32,
    pub dwReserved: u32,
    pub lpwfxFormat: u32,
    // pub guid3DAlgorithm: GUID,
}

/// What IDirectSoundBuffer::GetCaps reports.
#[repr(C)]
#[derive(Debug, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct DSBCAPS {
    pub dwSize: u32,
    pub dwFlags: DSBCAPS_FLAGS,
    pub dwBufferBytes: u32,
    pub dwUnlockTransferRate: u32,
    pub dwPlayCpuOverhead: u32,
}

/// Packed because Windows' WAVEFORMATEX is 18 bytes: cbSize sits at offset 16
/// with nothing after it, and callers size their buffers by that.
#[repr(C, packed)]
#[derive(
    Debug, zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::Immutable, zerocopy::KnownLayout,
)]
pub struct WAVEFORMATEX {
    pub wFormatTag: u16,
    pub nChannels: u16,
    pub nSamplesPerSec: u32,
    pub nAvgBytesPerSec: u32,
    pub nBlockAlign: u16,
    pub wBitsPerSample: u16,
    pub cbSize: u16,
}

pub const VTABLES: [(&str, &[&str]); 2] = [
    ("IDirectSound", IDirectSound::VTABLE_ENTRIES.as_slice()),
    (
        "IDirectSoundBuffer",
        IDirectSoundBuffer::VTABLE_ENTRIES.as_slice(),
    ),
];

/// Debug helper: dumps the mixed output to a .wav.
struct WavWrite {
    f: std::fs::File,
}

impl WavWrite {
    fn new(path: &str) -> Option<Self> {
        let f = match std::fs::File::create(path) {
            Ok(f) => f,
            Err(err) => {
                log::warn!("THESEUS_DSOUND_WAV: cannot create {path}: {err}");
                return None;
            }
        };
        let mut w = Self { f };
        if let Err(err) = w.write_header() {
            log::warn!("THESEUS_DSOUND_WAV: cannot write {path}: {err}");
            return None;
        }
        Some(w)
    }

    fn write_header(&mut self) -> std::io::Result<()> {
        use std::io::Write;

        use zerocopy::IntoBytes;

        #[repr(C)]
        #[derive(zerocopy::IntoBytes, zerocopy::Immutable)]
        struct Chunk {
            id: [u8; 4],
            chunk_size: u32,
        }

        #[repr(C)]
        #[derive(zerocopy::IntoBytes, zerocopy::Immutable, Default)]
        struct Fmt {
            format: u16,
            channels: u16,
            sample_rate: u32,
            byte_per_sec: u32,
            byte_per_block: u16,
            bits_per_sample: u16,
        }

        #[repr(C)]
        #[derive(zerocopy::IntoBytes, zerocopy::Immutable)]
        struct Header {
            file_header: Chunk,
            format: [u8; 4],
            fmt_header: Chunk,
            fmt: Fmt,
            data_header: Chunk,
        }

        let mut header = Header {
            file_header: Chunk {
                id: *b"RIFF",
                chunk_size: 0xffff_ffff,
            },
            format: *b"WAVE",
            fmt_header: Chunk {
                id: *b"fmt ",
                chunk_size: std::mem::size_of::<Fmt>() as u32,
            },
            fmt: Fmt {
                format: 1,
                channels: 2,
                sample_rate: HOST_RATE,
                bits_per_sample: 16,
                ..Default::default()
            },
            data_header: Chunk {
                id: *b"data",
                chunk_size: 0xffff_ffff,
            },
        };

        let fmt = &mut header.fmt;
        fmt.byte_per_block = fmt.channels * fmt.bits_per_sample / 8;
        fmt.byte_per_sec = fmt.sample_rate * fmt.byte_per_block as u32;

        self.f.write_all(header.as_bytes())?;

        Ok(())
    }

    fn write(&mut self, data: &[u8]) {
        use std::io::Write;
        // A failed debug dump is dropped data, not a fatal error.
        let _ = self.f.write_all(data);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Buffer, DEVICE_GUID, DS_OK, DSBCAPS_FLAGS, DSBLOCK, DSERR_INVALIDPARAM, DSERR_NODRIVER,
        DirectSoundCreate, DirectSoundEnumerateA, E_NOINTERFACE, IDirectSound, IDirectSoundBuffer,
        IID_IDIRECTSOUNDBUFFER, WaveFormat, init, lock,
    };
    use runtime::{BlockCache, CPU, Context, Memory};

    /// The kernel32 process heap is global; tests that replace it must not
    /// overlap, or one test frees and reuses blocks another is checking.
    static HEAP_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn heap_test_guard() -> std::sync::MutexGuard<'static, ()> {
        HEAP_TESTS.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn context() -> Context {
        Context {
            cpu: CPU::default(),
            thread_handle: 0,
            thread_id: 0,
            memory: Memory::leak_new(0x10000),
            blocks: &[],
            cache: BlockCache::default(),
            recent: [Context::return_from_x86; 4],
        }
    }

    fn insert_buffer(handle: u32, addr: u32, size: u32) {
        insert_buffer_at(handle, addr, size, 0.0)
    }

    fn insert_buffer_at(handle: u32, addr: u32, size: u32, cursor: f64) {
        init();
        lock().buffers.insert(
            handle,
            Buffer {
                refs: 1,
                addr,
                size,
                format: WaveFormat {
                    channels: 1,
                    bits: 8,
                    rate: 22050,
                },
                primary: false,
                caps_flags: DSBCAPS_FLAGS::default(),
                playing: false,
                looping: false,
                cursor,
                volume: 0,
                pan: 0,
            },
        );
    }

    #[test]
    fn dsound_object_lifetime_addref_release() {
        // The IDirectSound object answers IUnknown and its own IID with
        // `this` +AddRef, counts real references, and frees the interface
        // block on the last Release.
        let _heap = heap_test_guard();
        let mut ctx = context();
        init();
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x1000);
        }
        unsafe {
            if IDirectSound::VTABLE == 0 {
                IDirectSound::VTABLE = 0x6666;
            }
        }

        const PPV: u32 = 0x5000;
        const RIID: u32 = 0x6000;
        assert_eq!(DirectSoundCreate(&mut ctx, 0, PPV, 0), 0); // DS_OK
        let ds = ctx.memory.read::<u32>(PPV);
        assert_eq!(ctx.memory.read::<u32>(ds), 0x6666);
        assert_eq!(lock().objects.get(&ds), Some(&1));

        ctx.memory.write(RIID, crate::dplayx::IID_IUnknown);
        assert_eq!(IDirectSound::QueryInterface(&mut ctx, ds, RIID, PPV + 4), 0);
        assert_eq!(ctx.memory.read::<u32>(PPV + 4), ds);
        assert_eq!(lock().objects.get(&ds), Some(&2));

        ctx.memory
            .write(RIID, crate::ddraw::GUID::new(0xdead, 0, 0, [0; 8]));
        assert_eq!(
            IDirectSound::QueryInterface(&mut ctx, ds, RIID, PPV + 4),
            E_NOINTERFACE
        );
        assert_eq!(ctx.memory.read::<u32>(PPV + 4), 0);

        assert_eq!(IDirectSound::AddRef(&mut ctx, ds), 3);
        assert_eq!(IDirectSound::Release(&mut ctx, ds), 2);
        assert_eq!(IDirectSound::Release(&mut ctx, ds), 1);
        assert_eq!(IDirectSound::Release(&mut ctx, ds), 0);
        assert!(!lock().objects.contains_key(&ds));
    }

    #[test]
    fn buffer_query_interface_answers_its_iid() {
        // A buffer's QueryInterface returns `this` +AddRef for IUnknown and
        // IID_IDirectSoundBuffer, and E_NOINTERFACE for anything else.
        let mut ctx = context();
        insert_buffer(0xabcd, 0x8000, 0x100);

        const PPV: u32 = 0x5000;
        const RIID: u32 = 0x6000;
        ctx.memory.write(RIID, IID_IDIRECTSOUNDBUFFER);
        assert_eq!(
            IDirectSoundBuffer::QueryInterface(&mut ctx, 0xabcd, RIID, PPV),
            0
        );
        assert_eq!(ctx.memory.read::<u32>(PPV), 0xabcd);
        assert_eq!(lock().buffers.get(&0xabcd).unwrap().refs, 2);

        ctx.memory.write(RIID, crate::dplayx::IID_IUnknown);
        assert_eq!(
            IDirectSoundBuffer::QueryInterface(&mut ctx, 0xabcd, RIID, PPV),
            0
        );
        assert_eq!(lock().buffers.get(&0xabcd).unwrap().refs, 3);

        ctx.memory
            .write(RIID, crate::ddraw::GUID::new(0xdead, 0, 0, [0; 8]));
        assert_eq!(
            IDirectSoundBuffer::QueryInterface(&mut ctx, 0xabcd, RIID, PPV),
            E_NOINTERFACE
        );
        assert_eq!(ctx.memory.read::<u32>(PPV), 0);

        lock().buffers.remove(&0xabcd);
    }

    #[test]
    fn lock_wraps_a_region_past_the_buffer_end() {
        let mut ctx = context();
        insert_buffer(0xabce, 0x8000, 0x100);

        // Lock 0x30 bytes at offset 0xe0 in a 0x100-byte buffer: 0x20 up to
        // the end and 0x10 wrapped around to the start.
        let result = IDirectSoundBuffer::Lock(
            &mut ctx,
            0xabce,
            0xe0,
            0x30,
            0x4000,
            0x4004,
            0x4008,
            0x400c,
            DSBLOCK::default(),
        );
        assert_eq!(result, 0); // DS_OK
        assert_eq!(ctx.memory.read::<u32>(0x4000), 0x80e0);
        assert_eq!(ctx.memory.read::<u32>(0x4004), 0x20);
        assert_eq!(ctx.memory.read::<u32>(0x4008), 0x8000);
        assert_eq!(ctx.memory.read::<u32>(0x400c), 0x10);

        lock().buffers.remove(&0xabce);
    }

    #[test]
    fn lock_rejects_an_out_of_range_region() {
        let mut ctx = context();
        insert_buffer(0xabc1, 0x8000, 0x100);

        // Offset past the end and a request larger than the buffer both fail.
        let result = IDirectSoundBuffer::Lock(
            &mut ctx,
            0xabc1,
            0x200,
            0x10,
            0x4000,
            0x4004,
            0x4008,
            0x400c,
            DSBLOCK::default(),
        );
        assert_eq!(result, DSERR_INVALIDPARAM);
        let result = IDirectSoundBuffer::Lock(
            &mut ctx,
            0xabc1,
            0x10,
            0x200,
            0x4000,
            0x4004,
            0x4008,
            0x400c,
            DSBLOCK::default(),
        );
        assert_eq!(result, DSERR_INVALIDPARAM);

        lock().buffers.remove(&0xabc1);
    }

    #[test]
    fn lock_from_write_cursor_starts_a_frame_past_playback() {
        let mut ctx = context();
        // 1-channel 8-bit PCM: one byte per frame, so the play cursor at
        // frame 0x40 sits at byte 0x40 and the write cursor a frame ahead.
        insert_buffer_at(0xabc2, 0x8000, 0x100, 64.0);

        let result = IDirectSoundBuffer::Lock(
            &mut ctx,
            0xabc2,
            0,
            0x10,
            0x4000,
            0x4004,
            0x4008,
            0x400c,
            DSBLOCK::FROMWRITECURSOR,
        );
        assert_eq!(result, 0); // DS_OK
        assert_eq!(ctx.memory.read::<u32>(0x4000), 0x8041);
        assert_eq!(ctx.memory.read::<u32>(0x4004), 0x10);
        assert_eq!(ctx.memory.read::<u32>(0x4008), 0);
        assert_eq!(ctx.memory.read::<u32>(0x400c), 0);

        lock().buffers.remove(&0xabc2);
    }

    #[test]
    fn frame_at_returns_silence_for_out_of_range_8bit_samples() {
        let mut ctx = context();
        let mono = Buffer {
            refs: 1,
            addr: 0x10000,
            size: 0x100,
            format: WaveFormat {
                channels: 1,
                bits: 8,
                rate: 22050,
            },
            primary: false,
            caps_flags: DSBCAPS_FLAGS::default(),
            playing: false,
            looping: false,
            cursor: 0.0,
            volume: 0,
            pan: 0,
        };
        // 128 is silence; an out-of-range mono frame should be (0, 0).
        assert_eq!(mono.frame_at(&ctx.memory, 0), (0, 0));

        let mut stereo = mono;
        stereo.format.channels = 2;
        // Both channels out of range.
        assert_eq!(stereo.frame_at(&ctx.memory, 0), (0, 0));

        // Write silence to the last byte so left is in range and right is OOB.
        ctx.memory.write::<u8>(0xFFFF, 128);
        stereo.addr = 0xFFFF;
        assert_eq!(stereo.frame_at(&ctx.memory, 0), (0, 0));
    }

    fn playing_buffer(handle: u32, addr: u32, size: u32, looping: bool) {
        init();
        lock().buffers.insert(
            handle,
            Buffer {
                refs: 1,
                addr,
                size,
                format: WaveFormat {
                    channels: 1,
                    bits: 8,
                    // Half the host rate: two output frames per source frame.
                    rate: super::HOST_RATE / 2,
                },
                primary: false,
                caps_flags: DSBCAPS_FLAGS::default(),
                playing: true,
                looping,
                cursor: 0.0,
                volume: 0,
                pan: 0,
            },
        );
    }

    /// The mixer consumes a playing buffer at its source rate and stops a
    /// one-shot at the end rather than marching into trailing memory.
    #[test]
    fn mix_chunk_advances_playback_and_stops_one_shots() {
        let mut ctx = context();
        let looped = 0xabc3;
        let one_shot = 0xabc4;
        // 0x2000 frames at half rate: a chunk of 1024 host frames consumes
        // 512 source frames — well short of the end.
        playing_buffer(looped, 0x8000, 0x2000, true);
        playing_buffer(one_shot, 0xc000, 0x40, false);
        for i in 0..0x2000u32 {
            ctx.memory.write::<u8>(0x8000 + i, 160);
        }
        for i in 0..0x40u32 {
            ctx.memory.write::<u8>(0xc000 + i, 160);
        }

        {
            let mut state = lock();
            state.mix_chunk(&ctx.memory);
            assert_eq!(state.buffers[&looped].cursor, 512.0);
            let buffer = &state.buffers[&one_shot];
            assert!(!buffer.playing);
            assert_eq!(buffer.cursor, 0.0);
        }
        lock().buffers.remove(&looped);
        lock().buffers.remove(&one_shot);
    }

    /// An output sample between two source frames blends them: halfway
    /// between mono i16 frames 0 and 1000 the mix is 500.
    #[test]
    fn sample_interpolates_between_source_frames() {
        let mut ctx = context();
        ctx.memory.write::<i16>(0x8000, 0);
        ctx.memory.write::<i16>(0x8002, 1000);
        let buffer = Buffer {
            refs: 1,
            addr: 0x8000,
            size: 4,
            format: WaveFormat {
                channels: 1,
                bits: 16,
                rate: 22050,
            },
            primary: false,
            caps_flags: DSBCAPS_FLAGS::default(),
            playing: true,
            looping: false,
            cursor: 0.5,
            volume: 0,
            pan: 0,
        };
        let (left, right) = buffer.sample(&ctx.memory);
        assert_eq!(left, 500.0);
        assert_eq!(right, 500.0);
    }

    /// Pan and volume attenuate in decibels: -2000 hundredths dB (-20dB) is
    /// a tenth of the amplitude.
    #[test]
    fn gains_apply_volume_and_pan_in_decibels() {
        let buffer = |volume, pan| Buffer {
            refs: 1,
            addr: 0x8000,
            size: 0x10,
            format: WaveFormat::default(),
            primary: false,
            caps_flags: DSBCAPS_FLAGS::default(),
            playing: true,
            looping: false,
            cursor: 0.0,
            volume,
            pan,
        };
        let (left, right) = buffer(0, 0).gains();
        assert_eq!((left, right), (1.0, 1.0));
        let (left, right) = buffer(-2000, 0).gains();
        assert!((left - 0.1).abs() < 1e-6 && (right - 0.1).abs() < 1e-6);
        // Pan right attenuates the left channel only.
        let (left, right) = buffer(0, 2000).gains();
        assert!((left - 0.1).abs() < 1e-6 && right == 1.0);
        // At the floor a buffer is silent.
        let (left, right) = buffer(-10000, 0).gains();
        assert_eq!((left, right), (0.0, 0.0));
    }

    #[test]
    fn direct_sound_enumerate_calls_the_callback() {
        // The enumeration reports the emulated primary device: the callback
        // receives (NULL GUID, "Primary Sound Driver", "dsound.dll",
        // context), and the arg strings are freed once it returns.
        let _heap = heap_test_guard();
        let mut ctx = context();
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x1000);
        }

        fn enum_cb(ctx: &mut Context) -> runtime::Cont {
            // Each call records its args in its own scratch area: the
            // primary driver at 0x3900, the named device at 0x3980.
            let call = ctx.memory.read::<u32>(0x3910);
            ctx.memory.write::<u32>(0x3910, call + 1);
            let base = if call == 0 { 0x3900 } else { 0x3980 };
            let esp = ctx.cpu.regs.esp;
            for i in 0..4u32 {
                let arg = ctx.memory.read::<u32>(esp.wrapping_add(4 * (i + 1)));
                ctx.memory.write::<u32>(base + i * 4, arg);
            }
            // Copy the strings (and the GUID) into scratch memory; they are
            // only valid for the duration of the call.
            for (dst, k) in [(base + 0x20, 8u32), (base + 0x40, 12u32)] {
                let src = ctx.memory.read::<u32>(esp.wrapping_add(k));
                for j in 0..64u32 {
                    let b = ctx.memory.read::<u8>(src.wrapping_add(j));
                    ctx.memory.write::<u8>(dst + j, b);
                    if b == 0 {
                        break;
                    }
                }
            }
            let guid = ctx.memory.read::<u32>(esp.wrapping_add(4));
            if guid != 0 {
                for j in 0..16u32 {
                    let b = ctx.memory.read::<u8>(guid.wrapping_add(j));
                    ctx.memory.write::<u8>(base + 0x60 + j, b);
                }
            }
            ctx.cpu.regs.eax = 1;
            ctx.ret32(16)
        }
        static BLOCKS: [(u32, runtime::ContFn); 2] = [
            (0x2000, enum_cb),
            (runtime::RETURN_FROM_X86_ADDR32, Context::return_from_x86),
        ];
        ctx.blocks = &BLOCKS;
        ctx.cpu.regs.esp = 0x3e00;

        assert_eq!(DirectSoundEnumerateA(&mut ctx, 0x2000, 0x5aba), DS_OK);
        assert_eq!(ctx.memory.read::<u32>(0x3900), 0); // NULL device GUID
        assert_eq!(ctx.memory.read::<u32>(0x390c), 0x5aba); // context
        assert_eq!(
            &ctx.memory.bytes[0x3920..0x3920 + 21],
            b"Primary Sound Driver\0"
        );
        assert_eq!(&ctx.memory.bytes[0x3940..0x3940 + 11], b"dsound.dll\0");

        // Windows lists every real device after the primary driver, each
        // under its own GUID, and apps may pick only from those.
        assert_eq!(ctx.memory.read::<u32>(0x3910), 2);
        assert_ne!(ctx.memory.read::<u32>(0x3980), 0);
        assert_eq!(&ctx.memory.bytes[0x39e0..0x39f0], &DEVICE_GUID);
        assert_eq!(ctx.memory.read::<u32>(0x398c), 0x5aba);
        assert_eq!(
            &ctx.memory.bytes[0x39a0..0x39a0 + 21],
            b"Theseus Audio Device\0"
        );
        assert_eq!(&ctx.memory.bytes[0x39c0..0x39c0 + 11], b"dsound.dll\0");

        // The arg strings and GUID were freed once each callback returned.
        let k32 = crate::kernel32::lock();
        for addr in [0x3904, 0x3908, 0x3980, 0x3984, 0x3988] {
            let block = ctx.memory.read::<u32>(addr);
            assert!(k32.process_heap.block_size(block).is_none(), "{addr:#x}");
        }
    }

    /// The GUID handed out by enumeration must open the device again, as
    /// must the null GUID; an unknown GUID has no driver behind it.
    #[test]
    fn direct_sound_create_accepts_the_enumerated_device_guid() {
        let _heap = heap_test_guard();
        let mut ctx = context();
        crate::kernel32::ensure_test_state();
        {
            let mut k32 = crate::kernel32::lock();
            k32.process_heap = crate::heap::Heap::new(0x1000, 0x1000);
        }
        ctx.memory.bytes[0x3000..0x3010].copy_from_slice(&DEVICE_GUID);
        assert_eq!(DirectSoundCreate(&mut ctx, 0x3000, 0x3800, 0), DS_OK);
        assert_ne!(ctx.memory.read::<u32>(0x3800), 0);

        ctx.memory.bytes[0x3100..0x3110].fill(0);
        assert_eq!(DirectSoundCreate(&mut ctx, 0x3100, 0x3804, 0), DS_OK);

        let mut other = DEVICE_GUID;
        other[0] ^= 1;
        ctx.memory.bytes[0x3200..0x3210].copy_from_slice(&other);
        assert_eq!(
            DirectSoundCreate(&mut ctx, 0x3200, 0x3808, 0),
            DSERR_NODRIVER
        );
        // A low, unreadable GUID pointer is not a device either.
        assert_eq!(DirectSoundCreate(&mut ctx, 0x10, 0x380c, 0), DSERR_NODRIVER);
    }
}
