use std::{
    collections::HashSet,
    mem::size_of,
    ops::Range,
    sync::{LazyLock, Mutex},
};

use runtime::{Context, Memory};
use zerocopy::{FromBytes, Immutable, IntoBytes};

use super::{MMSYSERR_NOERROR, MMSYSERR_NOTSUPPORTED};
use crate::{HANDLE, Handles, dsound::WAVEFORMATEX};

const MMSYSERR_INVALHANDLE: u32 = 5;
const MMSYSERR_INVALFLAG: u32 = 10;
const MMSYSERR_INVALPARAM: u32 = 11;
const ACMERR_NOTPOSSIBLE: u32 = 512;
const ACMERR_UNPREPARED: u32 = 514;
const QUERY: u32 = 0x01;
const NONREALTIME: u32 = 0x04;
const BLOCKALIGN: u32 = 0x04;
const START: u32 = 0x10;
const END: u32 = 0x20;
const PREPARED: u32 = 0x0002_0000;
const DONE: u32 = 0x0001_0000;

#[repr(C)]
#[derive(FromBytes, IntoBytes, Immutable)]
struct StreamHeader {
    size: u32,
    status: u32,
    user: u32,
    source: u32,
    source_size: u32,
    source_used: u32,
    source_user: u32,
    destination: u32,
    destination_size: u32,
    destination_used: u32,
    destination_user: u32,
    reserved: [u32; 10],
}

struct Adpcm {
    channels: usize,
    block_size: usize,
    frames_per_block: usize,
    coefficients: Vec<(i16, i16)>,
}

struct Stream {
    format: Adpcm,
    headers: HashSet<u32>,
}

static STREAMS: LazyLock<Mutex<Handles<Stream>>> = LazyLock::new(Default::default);

fn guest_range(memory: &Memory, address: u32, length: usize) -> Option<Range<usize>> {
    let start = address as usize;
    let end = start.checked_add(length)?;
    (start >= 0x1000 && end <= memory.bytes.len()).then_some(start..end)
}

fn word(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(data[offset..offset + 2].try_into().unwrap())
}

fn format_at(memory: &Memory, address: u32) -> Option<WAVEFORMATEX> {
    let range = guest_range(memory, address, size_of::<WAVEFORMATEX>())?;
    WAVEFORMATEX::read_from_bytes(&memory.bytes[range]).ok()
}

impl Adpcm {
    fn new(source: WAVEFORMATEX, extra: &[u8], destination: WAVEFORMATEX) -> Option<Self> {
        let channels = source.nChannels as usize;
        let block_size = source.nBlockAlign as usize;
        if source.wFormatTag != 2
            || source.wBitsPerSample != 4
            || !(1..=2).contains(&channels)
            || block_size < 7 * channels
            || destination.wFormatTag != 1
            || destination.wBitsPerSample != 16
            || destination.nChannels != source.nChannels
            || destination.nSamplesPerSec != source.nSamplesPerSec
            || destination.nBlockAlign as usize != channels * 2
            || extra.len() < 4
        {
            return None;
        }
        let frames_per_block = word(extra, 0) as usize;
        let coefficient_count = word(extra, 2) as usize;
        if !(2..=2 + (block_size - 7 * channels) * 2 / channels).contains(&frames_per_block)
            || !(1..=256).contains(&coefficient_count)
        {
            return None;
        }
        let coefficients = extra
            .get(4..4 + coefficient_count * 4)?
            .chunks_exact(4)
            .map(|pair| (word(pair, 0) as i16, word(pair, 2) as i16))
            .collect();
        Some(Self {
            channels,
            block_size,
            frames_per_block,
            coefficients,
        })
    }

    fn decode(&self, source: &[u8], limit: usize, flags: u32) -> Option<(usize, Vec<u8>)> {
        let mut output = Vec::new();
        let mut source_used = 0;
        let header_size = self.channels * 7;
        for block in source.chunks(self.block_size) {
            if block.len() < header_size
                || (block.len() != self.block_size && flags & BLOCKALIGN != 0)
            {
                break;
            }
            let mut frames = self
                .frames_per_block
                .min(2 + (block.len() - header_size) * 2 / self.channels);
            let available = (limit - output.len()) / (self.channels * 2);
            if frames > available {
                if flags & END == 0 || available < 2 || source_used + block.len() != source.len() {
                    break;
                }
                frames = available;
            }
            self.decode_block(block, frames, &mut output)?;
            source_used += block.len();
        }
        Some((source_used, output))
    }

    fn decode_block(&self, block: &[u8], frames: usize, output: &mut Vec<u8>) -> Option<()> {
        let mut state = [Channel::default(); 2];
        let channels = &mut state[..self.channels];
        for (index, channel) in channels.iter_mut().enumerate() {
            let sample = |field| word(block, field * self.channels + index * 2) as i16;
            channel.coefficients = *self.coefficients.get(block[index] as usize)?;
            channel.delta = i64::from(sample(1)).max(16);
            channel.latest = sample(3);
            channel.previous = sample(5);
        }
        for channel in channels.iter() {
            output.extend_from_slice(&channel.previous.to_le_bytes());
        }
        for channel in channels.iter() {
            output.extend_from_slice(&channel.latest.to_le_bytes());
        }
        let nibbles = block[self.channels * 7..]
            .iter()
            .flat_map(|&byte| [byte >> 4, byte & 15]);
        for (index, nibble) in nibbles.take((frames - 2) * self.channels).enumerate() {
            let sample = channels[index % self.channels].step(nibble);
            output.extend_from_slice(&sample.to_le_bytes());
        }
        Some(())
    }
}

#[derive(Default, Clone, Copy)]
struct Channel {
    coefficients: (i16, i16),
    delta: i64,
    previous: i16,
    latest: i16,
}

impl Channel {
    fn step(&mut self, nibble: u8) -> i16 {
        // Microsoft ADPCM adaptation factors, indexed by the unsigned code.
        const SCALE: [i64; 16] = [
            230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230,
        ];
        let code = i64::from(((nibble as i8) << 4) >> 4);
        let (a, b) = self.coefficients;
        let predicted =
            (i64::from(a) * i64::from(self.latest) + i64::from(b) * i64::from(self.previous)) / 256;
        let sample = (predicted + code * self.delta).clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        self.previous = self.latest;
        self.latest = sample;
        self.delta = (self.delta * SCALE[nibble as usize] / 256).clamp(16, i32::MAX.into());
        sample
    }
}

#[win32_derive::dllexport]
pub fn acmStreamOpen(
    ctx: &mut Context,
    output: u32,
    driver: HANDLE,
    source: u32,
    destination: u32,
    filter: u32,
    callback: u32,
    _instance: u32,
    flags: u32,
) -> u32 {
    if !driver.is_null() || filter != 0 || callback != 0 || flags & !(QUERY | NONREALTIME) != 0 {
        return MMSYSERR_NOTSUPPORTED;
    }
    let (Some(src), Some(dst)) = (
        format_at(&ctx.memory, source),
        format_at(&ctx.memory, destination),
    ) else {
        return MMSYSERR_INVALPARAM;
    };
    let Some(extra) = source
        .checked_add(size_of::<WAVEFORMATEX>() as u32)
        .and_then(|address| guest_range(&ctx.memory, address, src.cbSize as usize))
    else {
        return MMSYSERR_INVALPARAM;
    };
    let Some(format) = Adpcm::new(src, &ctx.memory.bytes[extra], dst) else {
        return ACMERR_NOTPOSSIBLE;
    };
    if flags & QUERY != 0 {
        return MMSYSERR_NOERROR;
    }
    let Some(output) = guest_range(&ctx.memory, output, 4) else {
        return MMSYSERR_INVALPARAM;
    };
    let stream = STREAMS.lock().unwrap().add(Stream {
        format,
        headers: HashSet::new(),
    });
    ctx.memory.bytes[output].copy_from_slice(&stream.to_raw().to_le_bytes());
    MMSYSERR_NOERROR
}

#[win32_derive::dllexport]
pub fn acmStreamClose(_ctx: &mut Context, stream: HANDLE, flags: u32) -> u32 {
    if flags != 0 {
        return MMSYSERR_INVALFLAG;
    }
    if STREAMS.lock().unwrap().remove(stream).is_none() {
        return MMSYSERR_INVALHANDLE;
    }
    MMSYSERR_NOERROR
}

fn header_at(memory: &Memory, address: u32) -> Option<(Range<usize>, StreamHeader)> {
    let range = guest_range(memory, address, size_of::<StreamHeader>())?;
    let header = StreamHeader::read_from_bytes(&memory.bytes[range.clone()]).ok()?;
    (header.size as usize >= size_of::<StreamHeader>()).then_some((range, header))
}

fn prepare(ctx: &mut Context, stream: HANDLE, address: u32, flags: u32, preparing: bool) -> u32 {
    if flags != 0 {
        return MMSYSERR_INVALFLAG;
    }
    let mut streams = STREAMS.lock().unwrap();
    let Some(stream) = streams.get_mut(stream) else {
        return MMSYSERR_INVALHANDLE;
    };
    let Some((range, mut header)) = header_at(&ctx.memory, address) else {
        return MMSYSERR_INVALPARAM;
    };
    if preparing {
        stream.headers.insert(address);
        header.status = PREPARED;
    } else {
        if !stream.headers.remove(&address) {
            return ACMERR_UNPREPARED;
        }
        header.status &= !PREPARED;
    }
    ctx.memory.bytes[range].copy_from_slice(header.as_bytes());
    MMSYSERR_NOERROR
}

#[win32_derive::dllexport]
pub fn acmStreamPrepareHeader(ctx: &mut Context, stream: HANDLE, header: u32, flags: u32) -> u32 {
    prepare(ctx, stream, header, flags, true)
}

#[win32_derive::dllexport]
pub fn acmStreamUnprepareHeader(ctx: &mut Context, stream: HANDLE, header: u32, flags: u32) -> u32 {
    prepare(ctx, stream, header, flags, false)
}

#[win32_derive::dllexport]
pub fn acmStreamConvert(ctx: &mut Context, stream: HANDLE, address: u32, flags: u32) -> u32 {
    if flags & !(BLOCKALIGN | START | END) != 0 {
        return MMSYSERR_INVALFLAG;
    }
    let streams = STREAMS.lock().unwrap();
    let Some(stream) = streams.get(stream) else {
        return MMSYSERR_INVALHANDLE;
    };
    if !stream.headers.contains(&address) {
        return ACMERR_UNPREPARED;
    }
    let Some((range, mut header)) = header_at(&ctx.memory, address) else {
        return MMSYSERR_INVALPARAM;
    };
    let (Some(src), Some(dst)) = (
        guest_range(&ctx.memory, header.source, header.source_size as usize),
        guest_range(
            &ctx.memory,
            header.destination,
            header.destination_size as usize,
        ),
    ) else {
        return MMSYSERR_INVALPARAM;
    };
    let Some((used, samples)) = stream
        .format
        .decode(&ctx.memory.bytes[src], dst.len(), flags)
    else {
        return ACMERR_NOTPOSSIBLE;
    };
    ctx.memory.bytes[dst.start..][..samples.len()].copy_from_slice(&samples);
    header.source_used = used as u32;
    header.destination_used = samples.len() as u32;
    header.status = PREPARED | DONE;
    ctx.memory.bytes[range].copy_from_slice(header.as_bytes());
    MMSYSERR_NOERROR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_interleaved_predictors_and_respects_output_length() {
        let format = Adpcm {
            channels: 2,
            block_size: 16,
            frames_per_block: 4,
            coefficients: vec![(256, 0)],
        };
        let block = [
            0, 0, 16, 0, 32, 0, 100, 0, 156, 255, 50, 0, 206, 255, 0x12, 0xfe,
        ];
        let expected = [50i16, -50, 100, -100, 116, -36, 100, -92];
        let expected_bytes = expected.map(i16::to_le_bytes).concat();
        assert_eq!(
            format.decode(&block, 16, 0),
            Some((16, expected_bytes.clone()))
        );
        assert_eq!(format.decode(&block, 12, 0), Some((0, vec![])));
        assert_eq!(
            format.decode(&block, 12, END),
            Some((16, expected_bytes[..12].to_vec()))
        );
        let mut invalid = block;
        invalid[0] = 1;
        assert_eq!(format.decode(&invalid, 16, 0), None);
    }
}
