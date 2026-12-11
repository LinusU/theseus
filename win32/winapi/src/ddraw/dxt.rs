use super::types::DDPIXELFORMAT;

pub(super) const FOURCC: u32 = 0x4;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Dxt {
    Dxt1,
    Dxt2Or3,
    Dxt4Or5,
}

impl Dxt {
    pub(super) fn from_format(format: &DDPIXELFORMAT) -> Option<Self> {
        if format.dwFlags & FOURCC == 0 {
            return None;
        }
        match &format.dwFourCC.to_le_bytes() {
            b"DXT1" => Some(Self::Dxt1),
            b"DXT2" | b"DXT3" => Some(Self::Dxt2Or3),
            b"DXT4" | b"DXT5" => Some(Self::Dxt4Or5),
            _ => None,
        }
    }

    pub(super) fn block_bytes(self) -> u32 {
        match self {
            Self::Dxt1 => 8,
            _ => 16,
        }
    }

    pub(super) fn size(self, width: u32, height: u32) -> u32 {
        width.div_ceil(4) * height.div_ceil(4) * self.block_bytes()
    }

    pub(super) fn decode(self, blocks: &[u8], width: u32, height: u32) -> Vec<u8> {
        let mut rgba = vec![0; width as usize * height as usize * 4];
        let stride = width as usize * 4;
        for (index, block) in blocks.chunks_exact(self.block_bytes() as usize).enumerate() {
            let block_columns = width.div_ceil(4) as usize;
            let x = index % block_columns * 4;
            let y = index / block_columns * 4;
            let color_block = &block[block.len() - 8..];
            let colors = colors(color_block, self == Self::Dxt1);
            let indices = u32::from_le_bytes(color_block[4..8].try_into().unwrap());
            let alpha = match self {
                Self::Dxt1 => [255; 16],
                Self::Dxt2Or3 => {
                    let bits = u64::from_le_bytes(block[..8].try_into().unwrap());
                    std::array::from_fn(|i| ((bits >> (4 * i)) & 15) as u8 * 17)
                }
                Self::Dxt4Or5 => interpolated_alpha(&block[..8]),
            };
            for row in 0..4.min(height as usize - y) {
                for column in 0..4.min(width as usize - x) {
                    let index = row * 4 + column;
                    let mut pixel = colors[(indices >> (2 * index) & 3) as usize];
                    pixel[3] = pixel[3].min(alpha[index]);
                    let dest = (y + row) * stride + (x + column) * 4;
                    rgba[dest..dest + 4].copy_from_slice(&pixel);
                }
            }
        }
        rgba
    }
}

fn colors(block: &[u8], allow_transparent: bool) -> [[u8; 4]; 4] {
    let first = u16::from_le_bytes([block[0], block[1]]);
    let second = u16::from_le_bytes([block[2], block[3]]);
    let a = super::ddraw::unpack_rgb565(first);
    let b = super::ddraw::unpack_rgb565(second);
    if allow_transparent && first <= second {
        [a, b, interpolate(a, b, 1, 1), [0; 4]]
    } else {
        [a, b, interpolate(a, b, 2, 1), interpolate(a, b, 1, 2)]
    }
}

fn interpolate(a: [u8; 4], b: [u8; 4], weight_a: u16, weight_b: u16) -> [u8; 4] {
    std::array::from_fn(|i| {
        ((weight_a * u16::from(a[i]) + weight_b * u16::from(b[i])) / (weight_a + weight_b)) as u8
    })
}

fn interpolated_alpha(block: &[u8]) -> [u8; 16] {
    let mut table = [block[0], block[1], 0, 0, 0, 0, 0, 255];
    let steps = if table[0] > table[1] { 7 } else { 5 };
    for i in 1..steps {
        table[i + 1] = (((steps - i) as u16 * u16::from(table[0]) + i as u16 * u16::from(table[1]))
            / steps as u16) as u8;
    }
    let indices = u64::from_le_bytes(block.try_into().unwrap()) >> 16;
    std::array::from_fn(|i| table[(indices >> (3 * i) & 7) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dxt1_decodes_transparency_and_partial_blocks() {
        let blocks = [
            0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0, 0xf8, 0, 0, 0, 0, 0, 0,
        ];
        let pixels = Dxt::Dxt1.decode(&blocks, 5, 2);
        for row in pixels.chunks_exact(20) {
            assert_eq!(row[..16], [0; 16]);
            assert_eq!(row[16..], [255, 0, 0, 255]);
        }
    }

    #[test]
    fn dxt3_and_dxt5_decode_alpha() {
        let mut block = [0; 16];
        block[0] = 0xf1;
        block[10..12].fill(0xff);
        block[12] = 0xff;
        let pixels = Dxt::Dxt2Or3.decode(&block, 2, 1);
        assert_eq!(pixels, [170, 170, 170, 17, 170, 170, 170, 255]);

        block[0] = 16;
        block[1] = 32;
        block[2] = 6 | (7 << 3);
        let pixels = Dxt::Dxt4Or5.decode(&block, 2, 1);
        assert_eq!(pixels, [170, 170, 170, 0, 170, 170, 170, 255]);
    }
}
