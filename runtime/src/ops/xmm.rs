use std::cmp::Ordering;

fn binop_ps(a: [u32; 4], b: [u32; 4], op: impl Fn(f32, f32) -> f32) -> [u32; 4] {
    std::array::from_fn(|i| op(f32::from_bits(a[i]), f32::from_bits(b[i])).to_bits())
}

fn bitop_ps(a: [u32; 4], b: [u32; 4], op: impl Fn(u32, u32) -> u32) -> [u32; 4] {
    std::array::from_fn(|i| op(a[i], b[i]))
}

pub fn addps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    binop_ps(a, b, |a, b| a + b)
}

pub fn subps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    binop_ps(a, b, |a, b| a - b)
}

pub fn mulps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    binop_ps(a, b, |a, b| a * b)
}

pub fn divps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    binop_ps(a, b, |a, b| a / b)
}

pub fn andps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    bitop_ps(a, b, |a, b| a & b)
}

pub fn andnps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    bitop_ps(a, b, |a, b| !a & b)
}

pub fn orps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    bitop_ps(a, b, |a, b| a | b)
}

pub fn xorps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    bitop_ps(a, b, |a, b| a ^ b)
}

fn unary_ps(a: [u32; 4], op: impl Fn(f32) -> f32) -> [u32; 4] {
    std::array::from_fn(|i| op(f32::from_bits(a[i])).to_bits())
}

pub fn sqrtps(a: [u32; 4]) -> [u32; 4] {
    unary_ps(a, |a| a.sqrt())
}

/// RSQRTPS and RCPPS are defined by Intel as approximations. The emulated host
/// uses the full-precision `1.0 / sqrt(x)` and `1.0 / x` results, which is
/// accurate enough to unblock translation; games that depend on the specific
/// low-precision seed value may need a more faithful approximation later.
pub fn rsqrtps(a: [u32; 4]) -> [u32; 4] {
    unary_ps(a, |a| 1.0 / a.sqrt())
}

pub fn rcpps(a: [u32; 4]) -> [u32; 4] {
    unary_ps(a, |a| 1.0 / a)
}

/// MINPS/MAXPS follow the x86 rule `SRC1 < SRC2 ? SRC1 : SRC2`, so the second
/// source operand is returned whenever either operand is NaN or the two values
/// compare equal — including the -0.0/+0.0 tie, which keeps src2's sign. The
/// select yields raw bits and the `a == b` bit-equality disjunct keeps LLVM
/// from folding it into fmin/fmax, which may pick either operand on the tie
/// (aarch64 fmin takes -0.0 regardless of order).
pub fn minps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    std::array::from_fn(|i| {
        if f32::from_bits(a[i]) < f32::from_bits(b[i]) || a[i] == b[i] {
            a[i]
        } else {
            b[i]
        }
    })
}

pub fn maxps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    std::array::from_fn(|i| {
        if f32::from_bits(a[i]) > f32::from_bits(b[i]) || a[i] == b[i] {
            a[i]
        } else {
            b[i]
        }
    })
}

pub fn shufps(a: [u32; 4], b: [u32; 4], imm8: u8) -> [u32; 4] {
    [
        a[(imm8 & 0x3) as usize],
        a[((imm8 >> 2) & 0x3) as usize],
        b[((imm8 >> 4) & 0x3) as usize],
        b[((imm8 >> 6) & 0x3) as usize],
    ]
}

pub fn unpcklps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [a[0], b[0], a[1], b[1]]
}

pub fn unpckhps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [a[2], b[2], a[3], b[3]]
}

pub fn unpcklpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [a[0], a[1], b[0], b[1]]
}

pub fn unpckhpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [a[2], a[3], b[2], b[3]]
}

pub fn shufpd(a: [u32; 4], b: [u32; 4], imm8: u8) -> [u32; 4] {
    let lo = (imm8 & 1) as usize * 2;
    let hi = ((imm8 >> 1) & 1) as usize * 2;
    [a[lo], a[lo + 1], b[hi], b[hi + 1]]
}

pub fn movss(dst: [u32; 4], src: u32) -> [u32; 4] {
    [src, dst[1], dst[2], dst[3]]
}

pub fn cvtsi2sd(dst: [u32; 4], src: u32) -> [u32; 4] {
    let mut out = dst;
    set_qword(&mut out, 0, (src as i32) as f64);
    out
}

pub fn cvtsd2si(src: [u32; 2]) -> u32 {
    cvt_f64_to_i32(qword2(src), false)
}

pub fn cvttsd2si(src: [u32; 2]) -> u32 {
    cvt_f64_to_i32(qword2(src), true)
}

pub fn cvtsd2ss(dst: [u32; 4], src: [u32; 2]) -> [u32; 4] {
    let mut out = dst;
    out[0] = (qword2(src) as f32).to_bits();
    out
}

pub fn cvtss2sd(dst: [u32; 4], src: u32) -> [u32; 4] {
    let mut out = dst;
    set_qword(&mut out, 0, f32::from_bits(src) as f64);
    out
}

pub fn cvtpd2ps(src: [u32; 4]) -> [u32; 4] {
    [
        (qword(src, 0) as f32).to_bits(),
        (qword(src, 1) as f32).to_bits(),
        0,
        0,
    ]
}

pub fn cvtps2pd(src: [u32; 4]) -> [u32; 4] {
    let mut out = [0u32; 4];
    set_qword(&mut out, 0, f32::from_bits(src[0]) as f64);
    set_qword(&mut out, 1, f32::from_bits(src[1]) as f64);
    out
}

pub fn cvtdq2ps(src: [u32; 4]) -> [u32; 4] {
    std::array::from_fn(|i| (src[i] as i32 as f32).to_bits())
}

pub fn cvtps2dq(src: [u32; 4]) -> [u32; 4] {
    std::array::from_fn(|i| cvt_f32_to_i32(src[i], false) as u32)
}

pub fn cvttps2dq(src: [u32; 4]) -> [u32; 4] {
    std::array::from_fn(|i| cvt_f32_to_i32(src[i], true) as u32)
}

pub fn cvtdq2pd(src: [u32; 4]) -> [u32; 4] {
    let mut out = [0u32; 4];
    set_qword(&mut out, 0, (src[0] as i32) as f64);
    set_qword(&mut out, 1, (src[1] as i32) as f64);
    out
}

pub fn cvtpd2dq(src: [u32; 4]) -> [u32; 4] {
    [
        cvt_f64_to_i32(qword(src, 0), false),
        cvt_f64_to_i32(qword(src, 1), false),
        0,
        0,
    ]
}

pub fn cvttpd2dq(src: [u32; 4]) -> [u32; 4] {
    [
        cvt_f64_to_i32(qword(src, 0), true),
        cvt_f64_to_i32(qword(src, 1), true),
        0,
        0,
    ]
}

fn to_bytes(a: [u32; 4]) -> [u8; 16] {
    let mut out = [0u8; 16];
    for i in 0..4 {
        for j in 0..4 {
            out[i * 4 + j] = (a[i] >> (j * 8)) as u8;
        }
    }
    out
}

fn from_bytes(b: [u8; 16]) -> [u32; 4] {
    let mut out = [0u32; 4];
    for i in 0..4 {
        for j in 0..4 {
            out[i] |= (b[i * 4 + j] as u32) << (j * 8);
        }
    }
    out
}

pub fn pslldq(a: [u32; 4], count: u64) -> [u32; 4] {
    if count >= 16 {
        return [0; 4];
    }
    let bytes = to_bytes(a);
    let count = count as usize;
    let mut out = [0u8; 16];
    out[count..16].copy_from_slice(&bytes[..16 - count]);
    from_bytes(out)
}

pub fn psrldq(a: [u32; 4], count: u64) -> [u32; 4] {
    if count >= 16 {
        return [0; 4];
    }
    let bytes = to_bytes(a);
    let count = count as usize;
    let mut out = [0u8; 16];
    out[..16 - count].copy_from_slice(&bytes[count..16]);
    from_bytes(out)
}

fn to_words(a: [u32; 4]) -> [u16; 8] {
    let mut out = [0u16; 8];
    for i in 0..4 {
        out[i * 2] = a[i] as u16;
        out[i * 2 + 1] = (a[i] >> 16) as u16;
    }
    out
}

fn from_words(w: [u16; 8]) -> [u32; 4] {
    let mut out = [0u32; 4];
    for i in 0..4 {
        out[i] = (w[i * 2] as u32) | ((w[i * 2 + 1] as u32) << 16);
    }
    out
}

fn to_qwords(a: [u32; 4]) -> [u64; 2] {
    [
        (a[0] as u64) | ((a[1] as u64) << 32),
        (a[2] as u64) | ((a[3] as u64) << 32),
    ]
}

fn from_qwords(q: [u64; 2]) -> [u32; 4] {
    [
        q[0] as u32,
        (q[0] >> 32) as u32,
        q[1] as u32,
        (q[1] >> 32) as u32,
    ]
}

pub fn psllw_xmm(a: [u32; 4], count: u64) -> [u32; 4] {
    let words = to_words(a);
    let out = words.map(|w| if count >= 16 { 0 } else { w << (count as u32) });
    from_words(out)
}

pub fn pslld_xmm(a: [u32; 4], count: u64) -> [u32; 4] {
    a.map(|w| if count >= 32 { 0 } else { w << (count as u32) })
}

pub fn psllq_xmm(a: [u32; 4], count: u64) -> [u32; 4] {
    let q = to_qwords(a);
    let out = q.map(|v| if count >= 64 { 0 } else { v << count });
    from_qwords(out)
}

pub fn psrlw_xmm(a: [u32; 4], count: u64) -> [u32; 4] {
    let words = to_words(a);
    let out = words.map(|w| if count >= 16 { 0 } else { w >> (count as u32) });
    from_words(out)
}

pub fn psrld_xmm(a: [u32; 4], count: u64) -> [u32; 4] {
    a.map(|w| if count >= 32 { 0 } else { w >> (count as u32) })
}

pub fn psrlq_xmm(a: [u32; 4], count: u64) -> [u32; 4] {
    let q = to_qwords(a);
    let out = q.map(|v| if count >= 64 { 0 } else { v >> count });
    from_qwords(out)
}

pub fn psraw_xmm(a: [u32; 4], count: u64) -> [u32; 4] {
    let words = to_words(a);
    let out = words.map(|w| {
        if count >= 16 {
            if (w as i16) < 0 { 0xffff } else { 0 }
        } else {
            ((w as i16) >> (count as u32)) as u16
        }
    });
    from_words(out)
}

pub fn punpcklbw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let mut out = [0u8; 16];
    for i in 0..8 {
        out[i * 2] = a[i];
        out[i * 2 + 1] = b[i];
    }
    from_bytes(out)
}

pub fn punpcklwd_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..4 {
        out[i * 2] = a[i];
        out[i * 2 + 1] = b[i];
    }
    from_words(out)
}

pub fn punpckldq_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [a[0], b[0], a[1], b[1]]
}

pub fn punpckhbw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let mut out = [0u8; 16];
    for i in 0..8 {
        out[i * 2] = a[i + 8];
        out[i * 2 + 1] = b[i + 8];
    }
    from_bytes(out)
}

pub fn punpckhwd_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..4 {
        out[i * 2] = a[i + 4];
        out[i * 2 + 1] = b[i + 4];
    }
    from_words(out)
}

pub fn punpckhdq_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [a[2], b[2], a[3], b[3]]
}

pub fn punpcklqdq_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [a[0], a[1], b[0], b[1]]
}

pub fn punpckhqdq_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [a[2], a[3], b[2], b[3]]
}

pub fn pshufd_xmm(src: [u32; 4], imm: u8) -> [u32; 4] {
    [
        src[(imm & 3) as usize],
        src[((imm >> 2) & 3) as usize],
        src[((imm >> 4) & 3) as usize],
        src[((imm >> 6) & 3) as usize],
    ]
}

pub fn pshuflw_xmm(src: [u32; 4], imm: u8) -> [u32; 4] {
    let w = to_words(src);
    let mut out = w;
    for i in 0..4 {
        out[i] = w[((imm >> (i * 2)) & 3) as usize];
    }
    from_words(out)
}

/// PSHUFB (SSSE3) shuffles the bytes of `dst` using the 128-bit control
/// mask. Each control byte's low four bits select a source byte; if the high
/// bit is set the result byte is zero.
pub fn pshufb_xmm(dst: [u32; 4], control: [u32; 4]) -> [u32; 4] {
    let dst = to_bytes(dst);
    let c = to_bytes(control);
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = if c[i] & 0x80 != 0 {
            0
        } else {
            dst[(c[i] & 0x0f) as usize]
        };
    }
    from_bytes(out)
}

/// PABSB (SSSE3) computes the absolute value of each packed signed byte.
pub fn pabsb_xmm(a: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    from_bytes(a.map(|v| (v as i8).wrapping_abs() as u8))
}

/// PABSW (SSSE3) computes the absolute value of each packed signed word.
pub fn pabsw_xmm(a: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    from_words(a.map(|v| (v as i16).wrapping_abs() as u16))
}

/// PABSD (SSSE3) computes the absolute value of each packed signed dword.
pub fn pabsd_xmm(a: [u32; 4]) -> [u32; 4] {
    std::array::from_fn(|i| (a[i] as i32).wrapping_abs() as u32)
}

/// PHADDW (SSSE3) adds adjacent 16-bit signed words horizontally. The first
/// four result words come from dest; the last four come from src.
pub fn phaddw_xmm(dest: [u32; 4], src: [u32; 4]) -> [u32; 4] {
    let d = to_words(dest);
    let s = to_words(src);
    from_words([
        (d[0] as i16).wrapping_add(d[1] as i16) as u16,
        (d[2] as i16).wrapping_add(d[3] as i16) as u16,
        (d[4] as i16).wrapping_add(d[5] as i16) as u16,
        (d[6] as i16).wrapping_add(d[7] as i16) as u16,
        (s[0] as i16).wrapping_add(s[1] as i16) as u16,
        (s[2] as i16).wrapping_add(s[3] as i16) as u16,
        (s[4] as i16).wrapping_add(s[5] as i16) as u16,
        (s[6] as i16).wrapping_add(s[7] as i16) as u16,
    ])
}

/// PMULHRSW (SSSE3) multiplies corresponding 16-bit signed words and keeps
/// the most-significant 16 bits with round-to-nearest.
pub fn pmulhrsw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a).map(|w| w as i16);
    let b = to_words(b).map(|w| w as i16);
    from_words(std::array::from_fn(|i| pmulhrsw_word(a[i], b[i])))
}

fn pmulhrsw_word(a: i16, b: i16) -> u16 {
    let prod = (a as i32) * (b as i32);
    let tmp = (prod >> 14) + 1;
    (tmp >> 1) as u16
}

/// PALIGNR (SSSE3) concatenates dest (high) and src (low), shifts right by
/// `count` bytes, and returns the low 128 bits. Counts of 32 or more return 0.
pub fn palignr_xmm(dest: [u32; 4], src: [u32; 4], count: u8) -> [u32; 4] {
    if count >= 32 {
        return [0; 4];
    }
    let mut composite = [0u8; 32];
    let s = to_bytes(src);
    let d = to_bytes(dest);
    composite[0..16].copy_from_slice(&s);
    composite[16..32].copy_from_slice(&d);
    let mut out = [0u8; 16];
    for (i, out_byte) in out.iter_mut().enumerate() {
        let idx = i + count as usize;
        if idx < 32 {
            *out_byte = composite[idx];
        }
    }
    from_bytes(out)
}

/// PHADDSW (SSSE3) adds adjacent 16-bit signed words horizontally, with
/// signed saturation.
pub fn phaddsw_xmm(dest: [u32; 4], src: [u32; 4]) -> [u32; 4] {
    let d = to_words(dest).map(|w| w as i16);
    let s = to_words(src).map(|w| w as i16);
    from_words([
        d[0].saturating_add(d[1]) as u16,
        d[2].saturating_add(d[3]) as u16,
        d[4].saturating_add(d[5]) as u16,
        d[6].saturating_add(d[7]) as u16,
        s[0].saturating_add(s[1]) as u16,
        s[2].saturating_add(s[3]) as u16,
        s[4].saturating_add(s[5]) as u16,
        s[6].saturating_add(s[7]) as u16,
    ])
}

/// PSIGNB (SSSE3) negates, zeroes, or keeps each destination byte
/// according to the sign of the corresponding byte in `src`.
pub fn psignb_xmm(dest: [u32; 4], src: [u32; 4]) -> [u32; 4] {
    let d = to_bytes(dest).map(|w| w as i8);
    let s = to_bytes(src).map(|w| w as i8);
    from_bytes(std::array::from_fn(|i| match s[i].cmp(&0) {
        std::cmp::Ordering::Less => d[i].wrapping_neg() as u8,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => d[i] as u8,
    }))
}

/// PSIGNW (SSSE3) negates, zeroes, or keeps each destination word
/// according to the sign of the corresponding word in `src`.
pub fn psignw_xmm(dest: [u32; 4], src: [u32; 4]) -> [u32; 4] {
    let d = to_words(dest).map(|w| w as i16);
    let s = to_words(src).map(|w| w as i16);
    from_words(std::array::from_fn(|i| match s[i].cmp(&0) {
        std::cmp::Ordering::Less => d[i].wrapping_neg() as u16,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => d[i] as u16,
    }))
}

/// PSIGND (SSSE3) negates, zeroes, or keeps each destination dword
/// according to the sign of the corresponding dword in `src`.
pub fn psignd_xmm(dest: [u32; 4], src: [u32; 4]) -> [u32; 4] {
    std::array::from_fn(|i| match (src[i] as i32).cmp(&0) {
        std::cmp::Ordering::Less => (dest[i] as i32).wrapping_neg() as u32,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => dest[i],
    })
}

/// PHADDD (SSSE3) adds adjacent 32-bit signed dwords horizontally. The first
/// two result dwords come from dest; the last two come from src.
pub fn phaddd_xmm(dest: [u32; 4], src: [u32; 4]) -> [u32; 4] {
    [
        (dest[0] as i32).wrapping_add(dest[1] as i32) as u32,
        (dest[2] as i32).wrapping_add(dest[3] as i32) as u32,
        (src[0] as i32).wrapping_add(src[1] as i32) as u32,
        (src[2] as i32).wrapping_add(src[3] as i32) as u32,
    ]
}

/// PHSUBW (SSSE3) subtracts adjacent 16-bit signed words horizontally. The
/// first four result words come from dest; the last four come from src.
pub fn phsubw_xmm(dest: [u32; 4], src: [u32; 4]) -> [u32; 4] {
    let d = to_words(dest).map(|w| w as i16);
    let s = to_words(src).map(|w| w as i16);
    from_words([
        d[0].wrapping_sub(d[1]) as u16,
        d[2].wrapping_sub(d[3]) as u16,
        d[4].wrapping_sub(d[5]) as u16,
        d[6].wrapping_sub(d[7]) as u16,
        s[0].wrapping_sub(s[1]) as u16,
        s[2].wrapping_sub(s[3]) as u16,
        s[4].wrapping_sub(s[5]) as u16,
        s[6].wrapping_sub(s[7]) as u16,
    ])
}

/// PHSUBD (SSSE3) subtracts adjacent 32-bit signed dwords horizontally. The
/// first two result dwords come from dest; the last two come from src.
pub fn phsubd_xmm(dest: [u32; 4], src: [u32; 4]) -> [u32; 4] {
    [
        (dest[0] as i32).wrapping_sub(dest[1] as i32) as u32,
        (dest[2] as i32).wrapping_sub(dest[3] as i32) as u32,
        (src[0] as i32).wrapping_sub(src[1] as i32) as u32,
        (src[2] as i32).wrapping_sub(src[3] as i32) as u32,
    ]
}

/// PMADDUBSW (SSSE3) multiplies each unsigned byte of `dest` by the
/// corresponding signed byte of `src`, adds each pair of adjacent 16-bit
/// products, and saturates the sum to a signed word.
pub fn pmaddubsw_xmm(dest: [u32; 4], src: [u32; 4]) -> [u32; 4] {
    let d = to_bytes(dest);
    let s = to_bytes(src).map(|b| b as i8);
    let mut out = [0u16; 8];
    for i in 0..8 {
        let lo = d[2 * i] as i32 * s[2 * i] as i32;
        let hi = d[2 * i + 1] as i32 * s[2 * i + 1] as i32;
        out[i] = (lo + hi).clamp(i16::MIN as i32, i16::MAX as i32) as u16;
    }
    from_words(out)
}

/// PHSUBSW (SSSE3) subtracts adjacent 16-bit signed words horizontally, with
/// signed saturation. The first four result words come from dest; the last
/// four come from src.
pub fn phsubsw_xmm(dest: [u32; 4], src: [u32; 4]) -> [u32; 4] {
    let d = to_words(dest).map(|w| w as i16);
    let s = to_words(src).map(|w| w as i16);
    from_words([
        d[0].saturating_sub(d[1]) as u16,
        d[2].saturating_sub(d[3]) as u16,
        d[4].saturating_sub(d[5]) as u16,
        d[6].saturating_sub(d[7]) as u16,
        s[0].saturating_sub(s[1]) as u16,
        s[2].saturating_sub(s[3]) as u16,
        s[4].saturating_sub(s[5]) as u16,
        s[6].saturating_sub(s[7]) as u16,
    ])
}

pub fn paddb_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = a[i].wrapping_add(b[i]);
    }
    from_bytes(out)
}

pub fn paddw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..8 {
        out[i] = a[i].wrapping_add(b[i]);
    }
    from_words(out)
}

pub fn paddd_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    std::array::from_fn(|i| a[i].wrapping_add(b[i]))
}

pub fn paddq_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_qwords(a);
    let b = to_qwords(b);
    let mut out = [0u64; 2];
    for i in 0..2 {
        out[i] = a[i].wrapping_add(b[i]);
    }
    from_qwords(out)
}

pub fn psubb_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = a[i].wrapping_sub(b[i]);
    }
    from_bytes(out)
}

pub fn psubw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..8 {
        out[i] = a[i].wrapping_sub(b[i]);
    }
    from_words(out)
}

pub fn psubd_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    std::array::from_fn(|i| a[i].wrapping_sub(b[i]))
}

pub fn psubq_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_qwords(a);
    let b = to_qwords(b);
    let mut out = [0u64; 2];
    for i in 0..2 {
        out[i] = a[i].wrapping_sub(b[i]);
    }
    from_qwords(out)
}

pub fn pand_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    bitop_ps(a, b, |a, b| a & b)
}

pub fn pandn_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    bitop_ps(a, b, |a, b| !a & b)
}

pub fn por_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    bitop_ps(a, b, |a, b| a | b)
}

pub fn pxor_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    bitop_ps(a, b, |a, b| a ^ b)
}

pub fn pcmpeqb_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = if a[i] == b[i] { 0xff } else { 0 };
    }
    from_bytes(out)
}

pub fn pcmpeqw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..8 {
        out[i] = if a[i] == b[i] { 0xffff } else { 0 };
    }
    from_words(out)
}

pub fn pcmpeqd_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    std::array::from_fn(|i| if a[i] == b[i] { 0xffff_ffff } else { 0 })
}

pub fn pcmpgtb_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = if (a[i] as i8) > (b[i] as i8) { 0xff } else { 0 };
    }
    from_bytes(out)
}

pub fn pcmpgtw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..8 {
        out[i] = if (a[i] as i16) > (b[i] as i16) {
            0xffff
        } else {
            0
        };
    }
    from_words(out)
}

pub fn pcmpgtd_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    std::array::from_fn(|i| {
        if (a[i] as i32) > (b[i] as i32) {
            0xffff_ffff
        } else {
            0
        }
    })
}

pub fn pavgb_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = ((a[i] as u16 + b[i] as u16 + 1) >> 1) as u8;
    }
    from_bytes(out)
}

pub fn pavgw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..8 {
        out[i] = ((a[i] as u32 + b[i] as u32 + 1) >> 1) as u16;
    }
    from_words(out)
}

pub fn pmaxub_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = a[i].max(b[i]);
    }
    from_bytes(out)
}

pub fn pminub_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = a[i].min(b[i]);
    }
    from_bytes(out)
}

pub fn pmaxsw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..8 {
        out[i] = (a[i] as i16).max(b[i] as i16) as u16;
    }
    from_words(out)
}

pub fn pminsw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..8 {
        out[i] = (a[i] as i16).min(b[i] as i16) as u16;
    }
    from_words(out)
}

pub fn paddusb_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = a[i].saturating_add(b[i]);
    }
    from_bytes(out)
}

pub fn paddusw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..8 {
        out[i] = a[i].saturating_add(b[i]);
    }
    from_words(out)
}

pub fn paddsb_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = (a[i] as i8).saturating_add(b[i] as i8) as u8;
    }
    from_bytes(out)
}

pub fn paddsw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..8 {
        out[i] = (a[i] as i16).saturating_add(b[i] as i16) as u16;
    }
    from_words(out)
}

pub fn psubusb_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = a[i].saturating_sub(b[i]);
    }
    from_bytes(out)
}

pub fn psubusw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..8 {
        out[i] = a[i].saturating_sub(b[i]);
    }
    from_words(out)
}

pub fn psubsb_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = (a[i] as i8).saturating_sub(b[i] as i8) as u8;
    }
    from_bytes(out)
}

pub fn psubsw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..8 {
        out[i] = (a[i] as i16).saturating_sub(b[i] as i16) as u16;
    }
    from_words(out)
}

pub fn packsswb_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u8; 16];
    for i in 0..16 {
        let src = if i < 8 { a[i] as i16 } else { b[i - 8] as i16 };
        out[i] = src.clamp(i8::MIN as i16, i8::MAX as i16) as u8;
    }
    from_bytes(out)
}

pub fn packssdw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let mut out = [0u16; 8];
    for i in 0..8 {
        let src = if i < 4 { a[i] as i32 } else { b[i - 4] as i32 };
        out[i] = src.clamp(i16::MIN as i32, i16::MAX as i32) as u16;
    }
    from_words(out)
}

pub fn packuswb_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u8; 16];
    for i in 0..16 {
        let src = if i < 8 { a[i] as i16 } else { b[i - 8] as i16 };
        out[i] = if src < 0 {
            0
        } else if src > 255 {
            255
        } else {
            src as u8
        };
    }
    from_bytes(out)
}

pub fn pshufhw_xmm(src: [u32; 4], imm: u8) -> [u32; 4] {
    let w = to_words(src);
    let mut out = w;
    for i in 0..4 {
        out[i + 4] = w[4 + ((imm >> (i * 2)) & 3) as usize];
    }
    from_words(out)
}

pub fn psrad_xmm(a: [u32; 4], count: u64) -> [u32; 4] {
    a.map(|w| {
        if count >= 32 {
            if (w as i32) < 0 { 0xffff_ffff } else { 0 }
        } else {
            ((w as i32) >> (count as u32)) as u32
        }
    })
}

pub fn movsd(dst: [u32; 4], src: [u32; 2]) -> [u32; 4] {
    [src[0], src[1], dst[2], dst[3]]
}

pub fn movhlps(dst: [u32; 4], src: [u32; 4]) -> [u32; 4] {
    [src[2], src[3], dst[2], dst[3]]
}

pub fn movlhps(dst: [u32; 4], src: [u32; 4]) -> [u32; 4] {
    [dst[0], dst[1], src[0], src[1]]
}

pub fn movlps(dst: [u32; 4], src: [u32; 2]) -> [u32; 4] {
    [src[0], src[1], dst[2], dst[3]]
}

pub fn movhps(dst: [u32; 4], src: [u32; 2]) -> [u32; 4] {
    [dst[0], dst[1], src[0], src[1]]
}

// MOVLPD/MOVHPD move the same 64-bit qword lane as their MOVLPS/MOVHPS
// counterparts; only the opcode and datatype hint differ.
pub fn movlpd(dst: [u32; 4], src: [u32; 2]) -> [u32; 4] {
    movlps(dst, src)
}

pub fn movhpd(dst: [u32; 4], src: [u32; 2]) -> [u32; 4] {
    movhps(dst, src)
}

/// MOVDDUP (SSE3) duplicates the low qword of the source into both
/// destination qwords.
pub fn movddup(src: [u32; 2]) -> [u32; 4] {
    [src[0], src[1], src[0], src[1]]
}

/// MOVSLDUP (SSE3) duplicates the even-indexed dword lanes.
pub fn movsldup(src: [u32; 4]) -> [u32; 4] {
    [src[0], src[0], src[2], src[2]]
}

/// MOVSHDUP (SSE3) duplicates the odd-indexed dword lanes.
pub fn movshdup(src: [u32; 4]) -> [u32; 4] {
    [src[1], src[1], src[3], src[3]]
}

/// HADDPS (SSE3) adds adjacent float lanes horizontally: the low half of
/// the result sums adjacent pairs of `a`, the high half sums `b`'s pairs.
pub fn haddps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let f = f32::from_bits;
    [
        (f(a[0]) + f(a[1])).to_bits(),
        (f(a[2]) + f(a[3])).to_bits(),
        (f(b[0]) + f(b[1])).to_bits(),
        (f(b[2]) + f(b[3])).to_bits(),
    ]
}

/// HSUBPS (SSE3) subtracts adjacent float lanes horizontally, in the same
/// lane layout as HADDPS.
pub fn hsubps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let f = f32::from_bits;
    [
        (f(a[0]) - f(a[1])).to_bits(),
        (f(a[2]) - f(a[3])).to_bits(),
        (f(b[0]) - f(b[1])).to_bits(),
        (f(b[2]) - f(b[3])).to_bits(),
    ]
}

/// HADDPD (SSE3) adds the two qword lanes of each source: low result is
/// a0+a1, high result is b0+b1.
pub fn haddpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let mut out = [0u32; 4];
    set_qword(&mut out, 0, qword(a, 0) + qword(a, 1));
    set_qword(&mut out, 1, qword(b, 0) + qword(b, 1));
    out
}

/// HSUBPD (SSE3) subtracts the two qword lanes of each source: low result
/// is a0-a1, high result is b0-b1.
pub fn hsubpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let mut out = [0u32; 4];
    set_qword(&mut out, 0, qword(a, 0) - qword(a, 1));
    set_qword(&mut out, 1, qword(b, 0) - qword(b, 1));
    out
}

/// ADDSUBPS (SSE3) subtracts the even float lanes and adds the odd lanes.
pub fn addsubps(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let f = f32::from_bits;
    [
        (f(a[0]) - f(b[0])).to_bits(),
        (f(a[1]) + f(b[1])).to_bits(),
        (f(a[2]) - f(b[2])).to_bits(),
        (f(a[3]) + f(b[3])).to_bits(),
    ]
}

/// ADDSUBPD (SSE3) subtracts the low qword lane and adds the high lane.
pub fn addsubpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let mut out = [0u32; 4];
    set_qword(&mut out, 0, qword(a, 0) - qword(b, 0));
    set_qword(&mut out, 1, qword(a, 1) + qword(b, 1));
    out
}

pub fn low_qword(xmm: [u32; 4]) -> [u32; 2] {
    [xmm[0], xmm[1]]
}

pub fn high_qword(xmm: [u32; 4]) -> [u32; 2] {
    [xmm[2], xmm[3]]
}

fn scalar_binop(a: u32, b: u32, op: impl Fn(f32, f32) -> f32) -> u32 {
    op(f32::from_bits(a), f32::from_bits(b)).to_bits()
}

pub fn addss(dst: [u32; 4], src: u32) -> [u32; 4] {
    [
        scalar_binop(dst[0], src, |a, b| a + b),
        dst[1],
        dst[2],
        dst[3],
    ]
}

pub fn subss(dst: [u32; 4], src: u32) -> [u32; 4] {
    [
        scalar_binop(dst[0], src, |a, b| a - b),
        dst[1],
        dst[2],
        dst[3],
    ]
}

pub fn mulss(dst: [u32; 4], src: u32) -> [u32; 4] {
    [
        scalar_binop(dst[0], src, |a, b| a * b),
        dst[1],
        dst[2],
        dst[3],
    ]
}

pub fn divss(dst: [u32; 4], src: u32) -> [u32; 4] {
    [
        scalar_binop(dst[0], src, |a, b| a / b),
        dst[1],
        dst[2],
        dst[3],
    ]
}

fn scalar_unary(a: u32, op: impl Fn(f32) -> f32) -> u32 {
    op(f32::from_bits(a)).to_bits()
}

pub fn sqrtss(dst: [u32; 4], src: u32) -> [u32; 4] {
    [scalar_unary(src, |a| a.sqrt()), dst[1], dst[2], dst[3]]
}

pub fn rsqrtss(dst: [u32; 4], src: u32) -> [u32; 4] {
    [
        scalar_unary(src, |a| 1.0 / a.sqrt()),
        dst[1],
        dst[2],
        dst[3],
    ]
}

pub fn rcpss(dst: [u32; 4], src: u32) -> [u32; 4] {
    [scalar_unary(src, |a| 1.0 / a), dst[1], dst[2], dst[3]]
}

pub fn minss(dst: [u32; 4], src: u32) -> [u32; 4] {
    // Same second-source rule as minps — see its comment for the bit-select.
    let res = if f32::from_bits(dst[0]) < f32::from_bits(src) || dst[0] == src {
        dst[0]
    } else {
        src
    };
    [res, dst[1], dst[2], dst[3]]
}

pub fn maxss(dst: [u32; 4], src: u32) -> [u32; 4] {
    let res = if f32::from_bits(dst[0]) > f32::from_bits(src) || dst[0] == src {
        dst[0]
    } else {
        src
    };
    [res, dst[1], dst[2], dst[3]]
}

pub fn cvtsi2ss(dst: [u32; 4], src: u32) -> [u32; 4] {
    [((src as i32) as f32).to_bits(), dst[1], dst[2], dst[3]]
}

pub fn cvtss2si(src: u32) -> u32 {
    cvt_f32_to_i32(src, false) as u32
}

pub fn cvttss2si(src: u32) -> u32 {
    cvt_f32_to_i32(src, true) as u32
}

pub fn cvtpi2ps(dst: [u32; 4], src: u64) -> [u32; 4] {
    let low = (src as u32) as i32;
    let high = (src >> 32) as i32;
    [
        (low as f32).to_bits(),
        (high as f32).to_bits(),
        dst[2],
        dst[3],
    ]
}

/// Float to signed-int conversion, as the x86 CVT/CVTT family specifies
/// it: `truncate` picks cvtt's truncation over the MXCSR-default
/// round-to-nearest-even, and NaN or out-of-i32-range inputs produce the
/// integer-indefinite value 0x8000_0000, not Rust's `as` semantics
/// (NaN -> 0, saturating).
fn cvt_f64_to_i32(f: f64, truncate: bool) -> u32 {
    let f = if truncate {
        f.trunc()
    } else {
        f.round_ties_even()
    };
    // NaN fails the containment test too, which is what we want.
    if !(-2147483648.0..2147483648.0).contains(&f) {
        return 0x8000_0000;
    }
    f as i32 as u32
}

fn cvt_f32_to_i32(src: u32, truncate: bool) -> i32 {
    cvt_f64_to_i32(f32::from_bits(src) as f64, truncate) as i32
}

pub fn cvtps2pi(src: [u32; 2]) -> u64 {
    let low = cvt_f32_to_i32(src[0], false) as u64 as u32 as u64;
    let high = (cvt_f32_to_i32(src[1], false) as u64) << 32;
    low | high
}

pub fn cvttps2pi(src: [u32; 2]) -> u64 {
    let low = cvt_f32_to_i32(src[0], true) as u64 as u32 as u64;
    let high = (cvt_f32_to_i32(src[1], true) as u64) << 32;
    low | high
}

fn compare_unordered(a: f32, b: f32) -> (bool, bool, bool) {
    // (CF, ZF, PF): (less, equal, unordered)
    if a.is_nan() || b.is_nan() {
        (true, true, true)
    } else if a == b {
        (false, true, false)
    } else if a < b {
        (true, false, false)
    } else {
        (false, false, false)
    }
}

pub fn comiss_update_flags(flags: crate::Flags, a: u32, b: u32) -> crate::Flags {
    let (cf, zf, pf) = compare_unordered(f32::from_bits(a), f32::from_bits(b));
    let mut flags = flags;
    flags.set(crate::Flags::CF, cf);
    flags.set(crate::Flags::ZF, zf);
    flags.set(crate::Flags::PF, pf);
    flags.remove(crate::Flags::OF | crate::Flags::SF | crate::Flags::AF);
    flags
}

pub fn ucomiss_update_flags(flags: crate::Flags, a: u32, b: u32) -> crate::Flags {
    // For emulation purposes the same unordered comparison is used as COMISS;
    // the real instructions differ only in SIMD invalid-operation exception
    // signaling, which is not modeled.
    comiss_update_flags(flags, a, b)
}

pub fn movmskps(src: [u32; 4]) -> u32 {
    ((src[0] >> 31) & 1) | ((src[1] >> 30) & 2) | ((src[2] >> 29) & 4) | ((src[3] >> 28) & 8)
}

pub fn cmpss(dst: [u32; 4], src: u32, predicate: u8) -> [u32; 4] {
    let a = f32::from_bits(dst[0]);
    let b = f32::from_bits(src);
    let result = match predicate {
        0 => a == b,
        1 => a < b,
        2 => a <= b,
        3 => a.is_nan() || b.is_nan(),
        4 => a != b,
        5 => !matches!(a.partial_cmp(&b), Some(Ordering::Less)),
        6 => matches!(a.partial_cmp(&b), Some(Ordering::Greater) | None),
        7 => !a.is_nan() && !b.is_nan(),
        _ => false,
    };
    [if result { 0xffff_ffff } else { 0 }, dst[1], dst[2], dst[3]]
}

fn qword(a: [u32; 4], n: usize) -> f64 {
    let low = a[n * 2] as u64;
    let high = (a[n * 2 + 1] as u64) << 32;
    f64::from_bits(low | high)
}

fn qword2(src: [u32; 2]) -> f64 {
    f64::from_bits((src[0] as u64) | ((src[1] as u64) << 32))
}

fn set_qword(out: &mut [u32; 4], n: usize, value: f64) {
    let bits = value.to_bits();
    out[n * 2] = bits as u32;
    out[n * 2 + 1] = (bits >> 32) as u32;
}

fn binop_pd(a: [u32; 4], b: [u32; 4], op: impl Fn(f64, f64) -> f64) -> [u32; 4] {
    let mut out = [0u32; 4];
    for n in 0..2 {
        set_qword(&mut out, n, op(qword(a, n), qword(b, n)));
    }
    out
}

pub fn addpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    binop_pd(a, b, |a, b| a + b)
}

pub fn subpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    binop_pd(a, b, |a, b| a - b)
}

pub fn mulpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    binop_pd(a, b, |a, b| a * b)
}

pub fn divpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    binop_pd(a, b, |a, b| a / b)
}

pub fn andpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    bitop_ps(a, b, |a, b| a & b)
}

pub fn andnpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    bitop_ps(a, b, |a, b| !a & b)
}

pub fn orpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    bitop_ps(a, b, |a, b| a | b)
}

pub fn xorpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    bitop_ps(a, b, |a, b| a ^ b)
}

fn scalar_binop_pd(dst: [u32; 4], src: [u32; 2], op: impl Fn(f64, f64) -> f64) -> [u32; 4] {
    let mut out = dst;
    set_qword(&mut out, 0, op(qword(dst, 0), qword2(src)));
    out
}

fn unary_pd(a: [u32; 4], op: impl Fn(f64) -> f64) -> [u32; 4] {
    let mut out = [0u32; 4];
    for n in 0..2 {
        set_qword(&mut out, n, op(qword(a, n)));
    }
    out
}

pub fn sqrtpd(a: [u32; 4]) -> [u32; 4] {
    unary_pd(a, |a| a.sqrt())
}

/// SQRTPD/SQRTSD and MINPD/MAXPD/MINSD/MAXSD share the single-precision
/// helpers' semantics: sqrt of a negative produces NaN, and the min/max pair
/// applies the same `SRC1 < SRC2 ? SRC1 : SRC2` rule — src2 on NaN or a tie.
pub fn minpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    binop_pd(a, b, |a, b| if a < b { a } else { b })
}

pub fn maxpd(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    binop_pd(a, b, |a, b| if a > b { a } else { b })
}

pub fn sqrtsd(dst: [u32; 4], src: [u32; 2]) -> [u32; 4] {
    let mut out = dst;
    set_qword(&mut out, 0, qword2(src).sqrt());
    out
}

pub fn minsd(dst: [u32; 4], src: [u32; 2]) -> [u32; 4] {
    let (a, b) = (qword(dst, 0), qword2(src));
    let mut out = dst;
    set_qword(&mut out, 0, if a < b { a } else { b });
    out
}

pub fn maxsd(dst: [u32; 4], src: [u32; 2]) -> [u32; 4] {
    let (a, b) = (qword(dst, 0), qword2(src));
    let mut out = dst;
    set_qword(&mut out, 0, if a > b { a } else { b });
    out
}

pub fn addsd(dst: [u32; 4], src: [u32; 2]) -> [u32; 4] {
    scalar_binop_pd(dst, src, |a, b| a + b)
}

pub fn subsd(dst: [u32; 4], src: [u32; 2]) -> [u32; 4] {
    scalar_binop_pd(dst, src, |a, b| a - b)
}

pub fn mulsd(dst: [u32; 4], src: [u32; 2]) -> [u32; 4] {
    scalar_binop_pd(dst, src, |a, b| a * b)
}

pub fn divsd(dst: [u32; 4], src: [u32; 2]) -> [u32; 4] {
    scalar_binop_pd(dst, src, |a, b| a / b)
}

pub fn cmpps(a: [u32; 4], b: [u32; 4], predicate: u8) -> [u32; 4] {
    std::array::from_fn(|i| {
        let a = f32::from_bits(a[i]);
        let b = f32::from_bits(b[i]);
        let result = match predicate {
            0 => a == b,
            1 => a < b,
            2 => a <= b,
            3 => a.is_nan() || b.is_nan(),
            4 => a != b,
            5 => !matches!(a.partial_cmp(&b), Some(Ordering::Less)),
            6 => matches!(a.partial_cmp(&b), Some(Ordering::Greater) | None),
            7 => !a.is_nan() && !b.is_nan(),
            _ => false,
        };
        if result { 0xffff_ffff } else { 0 }
    })
}

fn cmppd_result(a: f64, b: f64, predicate: u8) -> bool {
    match predicate {
        0 => a == b,
        1 => a < b,
        2 => a <= b,
        3 => a.is_nan() || b.is_nan(),
        4 => a != b,
        5 => !matches!(a.partial_cmp(&b), Some(Ordering::Less)),
        6 => matches!(a.partial_cmp(&b), Some(Ordering::Greater) | None),
        7 => !a.is_nan() && !b.is_nan(),
        _ => false,
    }
}

pub fn cmppd(a: [u32; 4], b: [u32; 4], predicate: u8) -> [u32; 4] {
    let mut out = [0u32; 4];
    for n in 0..2 {
        let bits = if cmppd_result(qword(a, n), qword(b, n), predicate) {
            0xffff_ffff_ffff_ffffu64
        } else {
            0
        };
        out[n * 2] = bits as u32;
        out[n * 2 + 1] = (bits >> 32) as u32;
    }
    out
}

pub fn cmpsd(dst: [u32; 4], src: [u32; 2], predicate: u8) -> [u32; 4] {
    let mut out = dst;
    let bits = if cmppd_result(qword(dst, 0), qword2(src), predicate) {
        0xffff_ffff_ffff_ffffu64
    } else {
        0
    };
    out[0] = bits as u32;
    out[1] = (bits >> 32) as u32;
    out
}

fn compare_unordered_f64(a: f64, b: f64) -> (bool, bool, bool) {
    if a.is_nan() || b.is_nan() {
        (true, true, true)
    } else if a == b {
        (false, true, false)
    } else if a < b {
        (true, false, false)
    } else {
        (false, false, false)
    }
}

pub fn comisd_update_flags(flags: crate::Flags, a: [u32; 2], b: [u32; 2]) -> crate::Flags {
    let (cf, zf, pf) = compare_unordered_f64(qword2(a), qword2(b));
    let mut flags = flags;
    flags.set(crate::Flags::CF, cf);
    flags.set(crate::Flags::ZF, zf);
    flags.set(crate::Flags::PF, pf);
    flags.remove(crate::Flags::OF | crate::Flags::SF | crate::Flags::AF);
    flags
}

pub fn ucomisd_update_flags(flags: crate::Flags, a: [u32; 2], b: [u32; 2]) -> crate::Flags {
    comisd_update_flags(flags, a, b)
}

pub fn movmskpd(src: [u32; 4]) -> u32 {
    ((src[1] >> 31) & 1) | (((src[3] >> 31) & 1) << 1)
}

pub fn pmovmskb_xmm(src: [u32; 4]) -> u32 {
    let bytes = to_bytes(src);
    (0..16).fold(0u32, |mask, i| mask | (((bytes[i] >> 7) as u32) << i))
}

pub fn pextrw_xmm(src: [u32; 4], sel: u8) -> u32 {
    let words = to_words(src);
    words[(sel & 7) as usize] as u32
}

pub fn pinsrw_xmm(dst: [u32; 4], src: u16, sel: u8) -> [u32; 4] {
    let mut words = to_words(dst);
    words[(sel & 7) as usize] = src;
    from_words(words)
}

pub fn psadbw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_bytes(a);
    let b = to_bytes(b);
    let low: u16 = (0..8).map(|i| a[i].abs_diff(b[i]) as u16).sum();
    let high: u16 = (8..16).map(|i| a[i].abs_diff(b[i]) as u16).sum();
    [low as u32, 0, high as u32, 0]
}

pub fn pmulhw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..8 {
        out[i] = ((a[i] as i16 as i32 * b[i] as i16 as i32) >> 16) as i16 as u16;
    }
    from_words(out)
}

pub fn pmulhuw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u16; 8];
    for i in 0..8 {
        out[i] = ((a[i] as u32 * b[i] as u32) >> 16) as u16;
    }
    from_words(out)
}

pub fn pmuludq_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let low = (a[0] as u64) * (b[0] as u64);
    let high = (a[2] as u64) * (b[2] as u64);
    from_qwords([low, high])
}

pub fn movd_to_xmm(src: u32) -> [u32; 4] {
    [src, 0, 0, 0]
}

pub fn movq_to_xmm(src: [u32; 2]) -> [u32; 4] {
    [src[0], src[1], 0, 0]
}

pub fn movq_from_xmm(src: [u32; 4]) -> u64 {
    (src[0] as u64) | ((src[1] as u64) << 32)
}

pub fn movq2dq(src: u64) -> [u32; 4] {
    [src as u32, (src >> 32) as u32, 0, 0]
}

pub fn pmullw_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    from_words(std::array::from_fn(|i| a[i].wrapping_mul(b[i])))
}

pub fn pmaddwd_xmm(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let a = to_words(a);
    let b = to_words(b);
    let mut out = [0u32; 4];
    for n in 0..4 {
        let lo = (a[n * 2] as i16 as i32).wrapping_mul(b[n * 2] as i16 as i32);
        let hi = (a[n * 2 + 1] as i16 as i32).wrapping_mul(b[n * 2 + 1] as i16 as i32);
        out[n] = lo.wrapping_add(hi) as u32;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dwords(x: f64) -> [u32; 2] {
        let bits = x.to_bits();
        [bits as u32, (bits >> 32) as u32]
    }

    fn dwords_array(a: f64, b: f64) -> [u32; 4] {
        let [a0, a1] = dwords(a);
        let [b0, b1] = dwords(b);
        [a0, a1, b0, b1]
    }

    #[test]
    fn min_max_return_the_second_source_on_nan_or_tie() {
        let one = 1.0f32.to_bits();
        let two = 2.0f32.to_bits();
        let nan = f32::NAN.to_bits();
        let pos_zero = 0.0f32.to_bits();
        let neg_zero = (-0.0f32).to_bits();

        // Ordered lanes pick the smaller/larger value.
        assert_eq!(minps([two, one, two, one], [one, two, one, two]), [one; 4]);
        assert_eq!(maxps([two, one, two, one], [one, two, one, two]), [two; 4]);

        // A NaN in either operand yields src2 verbatim, including the NaN.
        assert_eq!(
            minps([nan, two, nan, two], [one, nan, one, nan]),
            [one, nan, one, nan]
        );
        assert_eq!(
            maxps([nan, two, nan, two], [one, nan, one, nan]),
            [one, nan, one, nan]
        );

        // -0.0 and +0.0 compare equal, so src2 wins and keeps its sign.
        assert_eq!(minps([neg_zero; 4], [pos_zero; 4]), [pos_zero; 4]);
        assert_eq!(minps([pos_zero; 4], [neg_zero; 4]), [neg_zero; 4]);
        assert_eq!(maxps([neg_zero; 4], [pos_zero; 4]), [pos_zero; 4]);
        assert_eq!(maxps([pos_zero; 4], [neg_zero; 4]), [neg_zero; 4]);

        // The scalar forms follow the same rule on the low lane only.
        assert_eq!(minss([nan, two, two, two], one), [one, two, two, two]);
        assert_eq!(
            maxss([neg_zero, two, two, two], pos_zero),
            [pos_zero, two, two, two]
        );
    }

    #[test]
    fn psign_xmm_applies_the_source_sign_to_the_destination() {
        // dest dword lanes [7, -9, 3, 0], src lanes [-1, 2, 0, -1]
        let dest = [0x0000_0007, 0xffff_fff7, 3, 0];
        let src = [0xffff_ffff, 2, 0, 0xffff_ffff];
        assert_eq!(psignd_xmm(dest, src), [0xffff_fff9, 0xffff_fff7, 0, 0]);
        // dest byte lanes [5, -5, 7, -128, ...0], src [1, -1, 0, 1, ...0]
        let d = u32::from_le_bytes([5, 0xfb, 7, 0x80]);
        let s = u32::from_le_bytes([1, 0xff, 0, 1]);
        assert_eq!(
            psignb_xmm([d, 0, 0, 0], [s, 0, 0, 0])[0],
            u32::from_le_bytes([5, 5, 0, 0x80])
        );
        // psignw: dest [300, -300, 1, ...], src [-1, 0, -1, ...]
        let dw = u32::from_le_bytes([0x2c, 0x01, 0xd4, 0xfe]);
        let dw2 = u32::from_le_bytes([1, 0, 0, 0]);
        let sw = u32::from_le_bytes([0xff, 0xff, 0, 0]);
        let sw2 = u32::from_le_bytes([0xff, 0xff, 0, 0]);
        assert_eq!(
            psignw_xmm([dw, dw2, 0, 0], [sw, sw2, 0, 0])[..2],
            [
                u32::from_le_bytes([0xd4, 0xfe, 0, 0]),
                u32::from_le_bytes([0xff, 0xff, 0, 0])
            ]
        );
    }

    #[test]
    fn pd_unpack_shuffle_and_qword_moves() {
        let a = [1, 2, 3, 4];
        let b = [5, 6, 7, 8];
        assert_eq!(unpcklpd(a, b), [1, 2, 5, 6]);
        assert_eq!(unpckhpd(a, b), [3, 4, 7, 8]);
        assert_eq!(shufpd(a, b, 0x0), [1, 2, 5, 6]);
        assert_eq!(shufpd(a, b, 0x1), [3, 4, 5, 6]);
        assert_eq!(shufpd(a, b, 0x2), [1, 2, 7, 8]);
        assert_eq!(shufpd(a, b, 0x3), [3, 4, 7, 8]);
        assert_eq!(movlpd(a, [9, 10]), [9, 10, 3, 4]);
        assert_eq!(movhpd(a, [9, 10]), [1, 2, 9, 10]);
    }

    #[test]
    fn sse2_double_minmax_and_sqrt_follow_single_precision_rules() {
        let one = dwords(1.0);
        let four = dwords(4.0);
        let nan = dwords(f64::NAN);
        let pos_zero = dwords(0.0);
        let neg_zero = dwords(-0.0);
        let packed = |lo: [u32; 2], hi: [u32; 2]| [lo[0], lo[1], hi[0], hi[1]];

        // SQRTPD/SQRTSD apply f64 sqrt lane-wise; negative inputs give NaN,
        // and SQRTSD preserves the destination's high qword.
        assert_eq!(sqrtpd(packed(four, one)), packed(dwords(2.0), one));
        let s = sqrtsd(packed(one, four), dwords(-1.0));
        assert!(qword(s, 0).is_nan());
        assert_eq!(s[2..], four);

        // MINPD/MAXPD apply the same src2-on-NaN-or-tie rule as the ps forms.
        assert_eq!(
            minpd(packed(four, nan), packed(one, four)),
            packed(one, four)
        );
        assert_eq!(maxpd(packed(nan, four), packed(one, nan)), packed(one, nan));
        assert_eq!(
            minpd(packed(neg_zero, one), packed(pos_zero, one)),
            packed(pos_zero, one)
        );

        // The scalar forms update only the low qword.
        assert_eq!(minsd(packed(nan, four), one), packed(one, four));
        assert_eq!(
            maxsd(packed(pos_zero, four), neg_zero),
            packed(neg_zero, four)
        );
    }

    #[test]
    fn cvt_to_int_rounds_ties_even_and_reports_indefinite() {
        // Round-to-nearest-even: 2.5 -> 2 and 3.5 -> 4, not half-up.
        assert_eq!(cvtsd2si(dwords(2.5)), 2);
        assert_eq!(cvtsd2si(dwords(3.5)), 4);
        assert_eq!(cvtss2si(2.5f32.to_bits()), 2);
        // Truncating forms drop the fraction.
        assert_eq!(cvttsd2si(dwords(-2.9)), (-2i32) as u32);
        assert_eq!(cvttss2si(2.9f32.to_bits()), 2);
        // NaN, infinities, and out-of-range values yield the integer
        // indefinite value, not Rust's `as` result (0 or saturation).
        assert_eq!(cvtsd2si(dwords(f64::NAN)), 0x8000_0000);
        assert_eq!(cvttsd2si(dwords(f64::INFINITY)), 0x8000_0000);
        assert_eq!(cvtsd2si(dwords(2147483648.0)), 0x8000_0000);
        // -2^31 exactly is a valid result that happens to share the
        // indefinite bit pattern.
        assert_eq!(cvtsd2si(dwords(-2147483648.0)), 0x8000_0000);
        assert_eq!(cvttss2si(f32::NAN.to_bits()), 0x8000_0000);
        assert_eq!(
            cvttps2dq([f32::NAN.to_bits(), 1.9f32.to_bits(), 0, 0]),
            [0x8000_0000, 1, 0, 0]
        );
        assert_eq!(
            cvttpd2dq(dwords_array(2147483647.9, f64::NEG_INFINITY)),
            [2147483647, 0x8000_0000, 0, 0]
        );
    }

    #[test]
    fn pmovmskb_pextrw_pinsrw_move_xmm_word_lanes() {
        let xmm = [0x0004_0003, 0x0002_0001, 0x0008_0007, 0x0006_0005];
        assert_eq!(pmovmskb_xmm([0xffff_ffff; 4]), 0xffff);
        assert_eq!(pmovmskb_xmm([0; 4]), 0);
        assert_eq!(pmovmskb_xmm([0x0000_0080, 0, 0x8000_0000, 0]), 0x0801);
        assert_eq!(pextrw_xmm(xmm, 0), 3);
        assert_eq!(pextrw_xmm(xmm, 1), 4);
        assert_eq!(pextrw_xmm(xmm, 7), 6);
        assert_eq!(
            pinsrw_xmm(xmm, 0xabcd, 0),
            [0x0004_abcd, 0x0002_0001, 0x0008_0007, 0x0006_0005]
        );
        assert_eq!(
            pinsrw_xmm(xmm, 0xabcd, 7),
            [0x0004_0003, 0x0002_0001, 0x0008_0007, 0xabcd_0005]
        );
    }

    #[test]
    fn pshufb_xmm_shuffles_and_zeros_bytes() {
        // Source bytes 0..15 packed into four u32s.
        let src = [0x0302_0100, 0x0706_0504, 0x0b0a_0908, 0x0f0e_0d0c];
        // Control that reverses the 16 bytes.
        let control = [0x0c0d_0e0f, 0x0809_0a0b, 0x0405_0607, 0x0001_0203];
        assert_eq!(pshufb_xmm(src, control), control); // reversed == control

        // Zero every lane with the high bit, except lane 12 which selects byte 1.
        let mixed = [0x0000_0000, 0x0000_0000, 0x0000_0000, 0x0000_8001];
        assert_eq!(pshufb_xmm(src, mixed), [0, 0, 0, 1]);
    }

    #[test]
    fn pabsb_pabsw_pabsd_xmm_compute_packed_absolute_values() {
        // Each u32 is [byte0, byte1, byte2, byte3] little-endian.
        let b = [0x3421_8280, 0x0000_0000, 0x0000_0000, 0x0000_0000];
        // 0x80 (i8::MIN) stays 0x80; 0x82 (-126) becomes 0x7e (126).
        assert_eq!(pabsb_xmm(b), [0x3421_7e80, 0, 0, 0]);

        let w = [0x0001_8000, 0xfffe_0001, 0, 0];
        assert_eq!(pabsw_xmm(w), [0x0001_8000, 0x0002_0001, 0, 0]); // i16::MIN stays

        let d = [0x8000_0000, 0xffff_ffff, 0, 0];
        assert_eq!(pabsd_xmm(d), [0x8000_0000, 0x0000_0001, 0, 0]); // i32::MIN stays
    }

    #[test]
    fn phaddw_and_phaddd_xmm_add_adjacent_lanes() {
        // Dwords: dest[0]=1, dest[1]=2 -> 3; dest[2]=3, dest[3]=4 -> 7.
        //         src[0]=0x80000000 (i32::MIN), src[1]=1 -> 0x80000001;
        //         src[2]=0xfffffffe (-2), src[3]=0xffffffff (-1) -> -3 (0xfffffffd).
        let dest = [0x0000_0002, 0x0000_0001, 0x0000_0004, 0x0000_0003];
        let src = [0x0000_0001, 0x8000_0000, 0xffff_ffff, 0xffff_fffe];
        assert_eq!(phaddd_xmm(dest, src), [3, 7, 0x8000_0001, 0xffff_fffd]);

        // Words for phaddw_xmm: each u32 holds two words.
        let wa = [0x0002_0001, 0x0004_0003, 0x0006_0005, 0x0008_0007];
        let wb = [0xfffd_0002, 0x0001_8000, 0x0000_0000, 0x0000_0000];
        // dest pairs: (1,2)->3, (3,4)->7, (5,6)->11, (7,8)->15
        // src pairs: (2,-3)->0xffff, (1,-32768)->0x8001, (0,0)->0, (0,0)->0
        assert_eq!(
            phaddw_xmm(wa, wb),
            [0x0007_0003, 0x000f_000b, 0x8001_ffff, 0x0000_0000]
        );
    }

    #[test]
    fn phsubw_and_phsubd_xmm_subtract_adjacent_lanes() {
        // Dwords: dest[0]=2 - dest[1]=1 -> 1; dest[2]=4 - dest[3]=3 -> 1.
        //         src[0]=1 - src[1]=i32::MIN -> 0x80000001;
        //         src[2]=-1 - src[3]=-2 -> 1.
        let dest = [0x0000_0002, 0x0000_0001, 0x0000_0004, 0x0000_0003];
        let src = [0x0000_0001, 0x8000_0000, 0xffff_ffff, 0xffff_fffe];
        assert_eq!(phsubd_xmm(dest, src), [1, 1, 0x8000_0001, 1]);

        // Words: dest pairs (1,2)->-1, (3,4)->-1, (5,6)->-1, (7,8)->-1;
        // src pairs (2,-3)->5, (-32768,1)->0x7fff, (0,0)->0, (0,0)->0.
        let wa = [0x0002_0001, 0x0004_0003, 0x0006_0005, 0x0008_0007];
        let wb = [0xfffd_0002, 0x0001_8000, 0x0000_0000, 0x0000_0000];
        assert_eq!(
            phsubw_xmm(wa, wb),
            [0xffff_ffff, 0xffff_ffff, 0x7fff_0005, 0x0000_0000]
        );
    }

    #[test]
    fn pmaddubsw_xmm_multiplies_unsigned_by_signed_and_saturates() {
        // 2*3 + 2*3 = 12 in each word.
        assert_eq!(
            pmaddubsw_xmm([0x0202_0202; 4], [0x0303_0303; 4]),
            [0x000c_000c; 4]
        );
        // 255*127*2 saturates to 0x7fff; 255*(-128)*2 saturates to 0x8000.
        let d = [0xffff_ffff; 4];
        let s = [0x8080_7f7f, 0x8080_7f7f, 0x8080_7f7f, 0x8080_7f7f];
        assert_eq!(
            pmaddubsw_xmm(d, s),
            [0x8000_7fff, 0x8000_7fff, 0x8000_7fff, 0x8000_7fff]
        );
    }

    #[test]
    fn phsubsw_xmm_saturates_adjacent_word_subs() {
        // dest pairs: 0x7fff - 0xffff -> 0x7fff; 0 - 0 = 0;
        //             -32768 - 1 -> 0x8000; 1 - 2 -> 0xffff.
        let dest = [0xffff_7fff, 0x0000_0000, 0x0001_8000, 0x0002_0001];
        let src = [0; 4];
        assert_eq!(phsubsw_xmm(dest, src), [0x0000_7fff, 0xffff_8000, 0, 0]);
    }

    #[test]
    fn phaddsw_xmm_saturates_adjacent_word_adds() {
        // words: 1+2=3, 0x7fff+2=0x7fff, 0x8000+0xffff=0x8000, 0+1=1.
        let dest = [0x0002_0001, 0x0002_7fff, 0xffff_8000, 0x0001_0000];
        let src = [0; 4];
        assert_eq!(phaddsw_xmm(dest, src), [0x7fff_0003, 0x0001_8000, 0, 0]);
    }

    #[test]
    fn pmulhrsw_xmm_rounds_and_scales_signed_word_products() {
        // u32[0] = words [0x7fff, 0x4000]; u32[1] = [0x8000, 0x0000];
        // u32[2] = [0xffff, 0x7fff]; u32[3] = [0x0001, 0x0001].
        let a = [0x4000_7fff, 0x0000_8000, 0x7fff_ffff, 0x0001_0001];
        let b = [0x4000_7fff, 0x0000_4000, 0x7fff_7fff, 0x0001_0001];
        // 0x7fff*0x7fff=0x7ffe, 0x4000*0x4000=0x2000,
        // 0x8000*0x4000=0xc000, 0xffff*0x7fff=0xffff, 0x7fff*0x7fff=0x7ffe,
        // 0x0001*0x0001=0.
        assert_eq!(
            pmulhrsw_xmm(a, b),
            [0x2000_7ffe, 0x0000_c000, 0x7ffe_ffff, 0x0000_0000]
        );
    }

    #[test]
    fn palignr_xmm_extracts_shifted_concatenation() {
        let dest = [0x00010203, 0x04050607, 0x08090a0b, 0x0c0d0e0f];
        let src = [0x10111213, 0x14151617, 0x18191a1b, 0x1c1d1e1f];
        // count 4 drops 4 src bytes and appends 4 dest bytes.
        assert_eq!(
            palignr_xmm(dest, src, 4),
            [0x14151617, 0x18191a1b, 0x1c1d1e1f, 0x00010203]
        );
        // count 16 returns the original dest.
        assert_eq!(palignr_xmm(dest, src, 16), dest);
        // count 32 (or more) zeroes.
        assert_eq!(palignr_xmm(dest, src, 32), [0; 4]);
    }

    #[test]
    fn psadbw_and_high_multiplies_reduce_xmm_lanes() {
        let a = [0x0001_0002, 0x0003_0004, 0x0005_0006, 0x0007_0008];
        let b = [0x0001_0002, 0x0003_0004, 0x0005_0006, 0x0007_0008];
        assert_eq!(psadbw_xmm(a, b), [0, 0, 0, 0]);

        // low qword bytes: 02,00,01,00,04,00,03,00 vs 00.. gives sum 0x0a.
        // high qword bytes: 06,00,05,00,08,00,07,00 vs 00.. gives sum 0x1a.
        let c = [0, 0, 0, 0];
        assert_eq!(psadbw_xmm(a, c), [0x000a, 0, 0x001a, 0]);

        // 0x0001 * 0x0002 = 2, high word 0; 0x0003 * 0x0004 = 12, high word 0; etc.
        assert_eq!(pmulhuw_xmm(a, a), [0, 0, 0, 0]);

        // 0xffff * 0x0002 = 0x0001_fffe; high word 0x0001.
        let x = [0xffff_ffff, 0xffff_ffff, 0xffff_ffff, 0xffff_ffff];
        let y = [0x0002_0002, 0x0002_0002, 0x0002_0002, 0x0002_0002];
        assert_eq!(
            pmulhuw_xmm(x, y),
            [0x0001_0001, 0x0001_0001, 0x0001_0001, 0x0001_0001]
        );

        // 0x8000 * 0x0002 as signed i16: -32768 * 2 = -65536; high word 0xffff.
        let neg = [0x8000_8000; 4];
        assert_eq!(
            pmulhw_xmm(neg, y),
            [0xffff_ffff, 0xffff_ffff, 0xffff_ffff, 0xffff_ffff]
        );

        // 0x8000 * 0x8000 as signed i16: -32768 * -32768 = 0x4000_0000; high 0x4000.
        assert_eq!(
            pmulhw_xmm(neg, neg),
            [0x4000_4000, 0x4000_4000, 0x4000_4000, 0x4000_4000]
        );

        // low dword product: 0x0002_0001 * 0x0002_0001 = 0x0000000400040001.
        let u = [0x0002_0001, 0, 0x0002_0001, 0];
        let v = [0x0002_0001, 0, 0x0002_0001, 0];
        assert_eq!(
            pmuludq_xmm(u, v),
            [0x0004_0001, 0x0000_0004, 0x0004_0001, 0x0000_0004]
        );

        assert_eq!(movd_to_xmm(0x1234_5678), [0x1234_5678, 0, 0, 0]);
        assert_eq!(
            movq_to_xmm([0x9abcdef0, 0x12345678]),
            [0x9abcdef0, 0x12345678, 0, 0]
        );
        assert_eq!(
            movq_from_xmm([0x9abcdef0, 0x12345678, 0, 0]),
            0x123456789abcdef0
        );
        assert_eq!(movq2dq(0x123456789abcdef0), [0x9abcdef0, 0x12345678, 0, 0]);
    }

    #[test]
    fn pmullw_and_pmaddwd_combine_xmm_word_lanes() {
        // 0x0002 * 0x0003 = 6; all low words produce 6, wrapping gives low u16 6.
        let a = [0x0002_0002, 0x0002_0002, 0x0002_0002, 0x0002_0002];
        let b = [0x0003_0003, 0x0003_0003, 0x0003_0003, 0x0003_0003];
        assert_eq!(
            pmullw_xmm(a, b),
            [0x0006_0006, 0x0006_0006, 0x0006_0006, 0x0006_0006]
        );

        // PMADDWD: (1*3 + 2*3) = 9 in each dword. Words are [1,2,1,2,1,2,1,2].
        let x = [0x0002_0001, 0x0002_0001, 0x0002_0001, 0x0002_0001];
        let y = [0x0003_0003, 0x0003_0003, 0x0003_0003, 0x0003_0003];
        assert_eq!(pmaddwd_xmm(x, y), [0x0009, 0x0009, 0x0009, 0x0009]);

        // Negative signed words: (-2 * 3) + (-2 * 3) = -12 for each dword.
        let neg = [0xfffe_fffe, 0xfffe_fffe, 0xfffe_fffe, 0xfffe_fffe];
        assert_eq!(
            pmaddwd_xmm(neg, y),
            [0xffff_fff4, 0xffff_fff4, 0xffff_fff4, 0xffff_fff4]
        );
    }

    #[test]
    fn sse3_dup_moves_and_horizontal_ops() {
        // MOVDDUP copies the low qword into both lanes.
        assert_eq!(
            movddup([0x1234_5678, 0x9abc_def0]),
            [0x1234_5678, 0x9abc_def0, 0x1234_5678, 0x9abc_def0]
        );
        // MOVSLDUP/MOVSHDUP duplicate the even/odd dword lanes.
        assert_eq!(movsldup([1, 2, 3, 4]), [1, 1, 3, 3]);
        assert_eq!(movshdup([1, 2, 3, 4]), [2, 2, 4, 4]);

        // HADDPS: [a0+a1, a2+a3, b0+b1, b2+b3].
        let fa = |v: f32| v.to_bits();
        let a = [fa(1.0), fa(2.0), fa(3.0), fa(4.0)];
        let b = [fa(10.0), fa(20.0), fa(30.0), fa(40.0)];
        assert_eq!(haddps(a, b), [fa(3.0), fa(7.0), fa(30.0), fa(70.0)]);
        assert_eq!(hsubps(a, b), [fa(-1.0), fa(-1.0), fa(-10.0), fa(-10.0)]);

        // HADDPD/HSUBPD: [a0±a1, b0±b1] as f64 lanes.
        let da = dwords_array(1.5, 2.5);
        let db = dwords_array(10.0, 20.0);
        assert_eq!(haddpd(da, db), dwords_array(4.0, 30.0));
        assert_eq!(hsubpd(da, db), dwords_array(-1.0, -10.0));

        // ADDSUB*: even lanes subtract, odd lanes add.
        assert_eq!(addsubps(a, b), [fa(-9.0), fa(22.0), fa(-27.0), fa(44.0)]);
        assert_eq!(addsubpd(da, db), dwords_array(-8.5, 22.5));
    }
}
