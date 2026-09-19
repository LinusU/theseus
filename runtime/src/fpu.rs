//! FPU registers.

use bitflags::bitflags;

#[repr(C, packed)]
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    zerocopy::FromBytes,
    zerocopy::Immutable,
    zerocopy::IntoBytes,
    zerocopy::KnownLayout,
)]
pub struct F80 {
    pub significand: u64,
    pub sign_exponent: u16,
}

impl F80 {
    pub fn to_f64(self) -> f64 {
        let significand = self.significand;
        let sign_exponent = self.sign_exponent;
        let sign = if sign_exponent & 0x8000 != 0 {
            -1.0
        } else {
            1.0
        };
        let exponent = sign_exponent & 0x7fff;
        let value = match exponent {
            0..=0x7ffe => {
                let exponent = exponent.max(1) as i32 - 16383;
                let significand = (significand as f64) * 2f64.powi(-63);
                if exponent < -1022 {
                    if exponent < -1074 {
                        0.0
                    } else {
                        significand * 2f64.powi(-1022) * 2f64.powi(exponent + 1022)
                    }
                } else {
                    significand * 2f64.powi(exponent)
                }
            }
            0x7fff if significand == 1 << 63 => f64::INFINITY,
            0x7fff => f64::NAN,
            _ => unreachable!(),
        };
        value.copysign(sign)
    }

    pub fn from_f64(value: f64) -> Self {
        let bits = value.to_bits();
        let sign = ((bits >> 63) as u16) << 15;
        let exponent = ((bits >> 52) & 0x7ff) as u16;
        let fraction = bits & ((1u64 << 52) - 1);
        let (exponent, significand) = match exponent {
            0 if fraction == 0 => (0, 0),
            0 => {
                let highest_bit = 63 - fraction.leading_zeros();
                (15309 + highest_bit as u16, fraction << (63 - highest_bit))
            }
            0x7ff if fraction == 0 => (0x7fff, 1 << 63),
            0x7ff => (0x7fff, (1 << 63) | (fraction << 11)),
            exponent => (exponent + 15360, (1 << 63) | (fraction << 11)),
        };
        Self {
            significand,
            sign_exponent: sign | exponent,
        }
    }
}

bitflags! {
    pub struct Status: u16 {
        const C3 = 1 << 14;
        const C2 = 1 << 10;
        const C1 = 1 << 9;
        const C0 = 1 << 8;
    }
}

/// `Copy` so generated blocks can snapshot the whole register file into
/// a `let mut __fpu = ctx.cpu.fpu;` local — plain locals can't be aliased
/// by guest stores, so LLVM keeps `st_top`/`st[]` in registers instead of
/// reloading `ctx.cpu.fpu` fields after every `__mem.write`.
#[derive(Clone, Copy)]
pub struct FPU {
    /// FPU ST0 through ST7 registers.
    pub st: [f64; 8],
    /// Index of top of FPU stack; 8 when stack empty.
    pub st_top: usize,
    /// Per-register non-empty tag. FFREE clears a register's tag without
    /// moving TOP, so tags are tracked independently of `st_top`.
    pub tags: [bool; 8],
    /// The result of the last fcmp, used to generate status word.
    pub cmp: std::cmp::Ordering,
    /// The x87 condition-code bits produced by the last status-producing
    /// instruction.
    pub condition: u16,
    /// Control word, as managed by fldcw/fnstcw. Precision control is not
    /// modeled, but the rounding-control bits are honored.
    pub control: u16,
}

impl Default for FPU {
    fn default() -> Self {
        Self {
            st: [0.; 8],
            st_top: 8,
            tags: [false; 8],
            cmp: std::cmp::Ordering::Equal,
            condition: Status::C3.bits(),
            control: 0x037f,
        }
    }
}

impl FPU {
    #[cold]
    fn exception(_msg: &str) {
        // TODO: modify state bits etc.
        // At least ignoring these may allow programs to make some progress.
        // See note in https://github.com/joncampbell123/dosbox-x/issues/94 ,
        // "I've seen DOSBox SVN bail out on perfectly good demoscene programs because
        // of [not allowing underflow]."
        // Don't log because anatyda underflows thousands of times, eek.
        // log::warn!("{}", msg);
    }

    /// Get st(0), the current top of the FPU stack.
    #[inline]
    pub fn st0(&mut self) -> &mut f64 {
        let offset = self.st_offset(0);
        &mut self.st[offset]
    }

    #[inline]
    pub fn push(&mut self, val: f64) {
        if self.st_top == 0 {
            Self::exception("fpu stack overflow");
            return;
        }
        self.st_top -= 1;
        self.st[self.st_top] = val;
        self.tags[self.st_top] = true;
    }

    /// Popping (FSTP, FADDP, etc.) tags the freed register empty.
    #[inline]
    pub fn pop(&mut self) {
        if self.st_top == 8 {
            Self::exception("fpu stack underflow");
            return;
        }
        self.tags[self.st_top] = false;
        self.st_top += 1;
    }

    /// FINCSTP moves TOP up one slot; register contents and tags are
    /// unchanged, unlike a data pop. TOP is a 3-bit field that wraps
    /// mod 8 (8 is the empty sentinel, aliasing TOP = 0).
    #[inline]
    pub fn inc_top(&mut self) {
        self.st_top = (self.st_top + 1) % 8;
    }

    /// FFREE marks the referenced register's tag empty without moving TOP.
    #[inline]
    pub fn ffree(&mut self, ofs: usize) {
        let offset = self.st_offset(ofs);
        self.tags[offset] = false;
    }

    /// FFREEP marks the referenced register empty, then pops the stack.
    #[inline]
    pub fn ffreep(&mut self, ofs: usize) {
        self.ffree(ofs);
        self.pop();
    }

    /// FDECSTP moves the TOP pointer down without writing a value;
    /// the new ST(0) reads whatever the physical register last held.
    /// TOP wraps mod 8 (8 aliases TOP = 0, so FDECSTP goes to 7).
    #[inline]
    pub fn dec_top(&mut self) {
        self.st_top = (self.st_top + 7) % 8;
    }

    /// Index in self.st for a given ST0, ST1 etc reg. The underflow
    /// clamp is written `min(7)` so the returned index is provably < 8
    /// and the `st[]`/`tags[]` access carries no bounds check — same
    /// semantics as the early-return form (wrapping here instead
    /// regressed MM2's menu path ~4x).
    #[inline]
    fn st_offset(&self, ofs: usize) -> usize {
        let new = self.st_top + ofs;
        if new >= 8 {
            Self::exception("fpu stack underflow");
        }
        new.min(7)
    }

    #[inline]
    pub fn swap(&mut self, o1: usize, o2: usize) {
        let o1 = self.st_offset(o1);
        let o2 = self.st_offset(o2);
        self.st.swap(o1, o2);
    }

    #[inline]
    pub fn get(&self, ofs: usize) -> f64 {
        self.st[self.st_offset(ofs)]
    }

    #[inline]
    pub fn set(&mut self, ofs: usize, val: f64) {
        self.st[self.st_offset(ofs)] = val;
    }

    #[inline]
    pub fn set_cmp(&mut self, cmp: std::cmp::Ordering) {
        self.cmp = cmp;
        self.condition = match cmp {
            std::cmp::Ordering::Less => Status::C0.bits(),
            std::cmp::Ordering::Equal => Status::C3.bits(),
            std::cmp::Ordering::Greater => 0,
        };
    }

    /// FPREM/FPREM1: ST0 = ST0 rem ST1. On a completed reduction C2 clears
    /// and C0/C3/C1 report the low three quotient bits (Q2/Q1/Q0), which is
    /// how the classic fnstsw/sahf/jp loop detects completion. Both
    /// remainder forms finish in one step here, so C2 always clears.
    pub fn prem(&mut self, nearest: bool) {
        let st0 = self.get(0);
        let st1 = self.get(1);
        let (rem, quot) = if nearest {
            let q = (st0 / st1).round_ties_even();
            (st0 - q * st1, q)
        } else {
            (st0 % st1, (st0 / st1).trunc())
        };
        self.set(0, rem);
        let q = if quot.is_finite() {
            quot.abs() as u64
        } else {
            0
        };
        self.condition = (((q & 0b100) as u16) << 6) // Q2 -> C0
            | (((q & 0b010) as u16) << 13) // Q1 -> C3
            | (((q & 0b001) as u16) << 9); // Q0 -> C1
    }

    /// FXTRACT: decompose ST(0) into exponent (as an integer real) and
    /// significand such that `ST(0) == significand * 2^exponent` and
    /// `1 <= |significand| < 2` (or 0 for a zero input).  After the
    /// instruction ST(0) holds the significand and ST(1) the exponent.
    pub fn extract(&mut self) {
        let val = self.get(0);
        if !val.is_finite() || val == 0.0 {
            // For zero, infinity and NaN, both results carry the source sign.
            self.set(0, val);
            self.push(val);
            return;
        }
        // The exponent comes from the raw IEEE-754 fields: a log2().floor()
        // computation can round up for inputs just below a power of two
        // (e.g. the largest subnormal), yielding a significand below 1.0.
        let bits = val.to_bits();
        let biased = ((bits >> 52) & 0x7ff) as i64;
        let exp = if biased == 0 {
            // Subnormal: value = frac * 2^-1074, so its floor-log2
            // exponent is ilog2(frac) - 1074. val != 0, so frac != 0.
            let frac = bits & 0x000f_ffff_ffff_ffff;
            frac.ilog2() as i64 - 1074
        } else {
            biased - 1023
        };
        // Exact 2^exp without libm (powi underflows for subnormal
        // powers): exp is in [-1074, 1023], and a power of two in that
        // range is always representable.
        let scale = if exp >= -1022 {
            f64::from_bits(((exp + 1023) as u64) << 52)
        } else {
            f64::from_bits(1u64 << (exp + 1074))
        };
        let sig = val / scale;
        self.set(0, exp as f64);
        self.push(sig);
    }

    /// FBLD: load an 80-bit packed BCD integer from memory and push it.
    pub fn bld(&mut self, memory: &crate::Memory<'_>, addr: u32) {
        // `Memory::read` reports bad addresses and returns zeroed bytes,
        // which decode to a BCD zero, matching the existing fallback.
        let bytes = memory.read::<[u8; 10]>(addr);
        let sign = (bytes[9] & 0x80) != 0;
        let mut value: u64 = 0;
        for i in (0..9).rev() {
            let b = bytes[i];
            let low = (b & 0x0f) as u64;
            let high = (b >> 4) as u64;
            value = value * 100 + (high * 10 + low);
        }
        let mut result = value as f64;
        if sign {
            result = -result;
        }
        self.push(result);
    }

    /// FBSTP: store ST(0) as an 80-bit packed BCD integer, then pop.
    pub fn bstp(&mut self, memory: &mut crate::Memory<'_>, addr: u32) {
        // The packed-BCD field holds 18 digits, so the largest storable
        // magnitude is 999999999999999999. (An f64 literal for that value
        // would itself round to 1e18, so compare against 1e18 instead.)
        const MAX_BCD: f64 = 1.0e18;
        let val = self.round(self.get(0));
        // Non-finite values and finite magnitudes too large for 18 packed
        // digits store the packed-BCD indefinite encoding (all 0xff bytes),
        // matching masked invalid-operation behavior on real hardware.
        let mut bytes = [0xffu8; 10];
        if val.is_finite() && val.abs() < MAX_BCD {
            let sign = val.is_sign_negative();
            // `val` is already integral after `round`.
            let mut ival = val.abs() as u64;
            bytes = [0u8; 10];
            for byte in bytes[..9].iter_mut() {
                let low = (ival % 10) as u8;
                ival /= 10;
                let high = (ival % 10) as u8;
                ival /= 10;
                *byte = (high << 4) | low;
            }
            bytes[9] = if sign { 0x80 } else { 0x00 };
        }
        memory.write_bytes(addr, &bytes);
        self.pop();
    }

    #[inline]
    pub fn compare(&mut self, left: f64, right: f64) {
        let Some(cmp) = left.partial_cmp(&right) else {
            self.cmp = std::cmp::Ordering::Equal;
            self.condition = (Status::C0 | Status::C2 | Status::C3).bits();
            return;
        };
        self.set_cmp(cmp);
    }

    /// FCOMI/FUCOMI-family compares report through EFLAGS rather than the
    /// FPU status word: unordered sets ZF=PF=CF, less sets CF, equal sets ZF.
    #[inline]
    pub fn compare_flags(&self, left: f64, right: f64, flags: &mut crate::Flags) {
        let (zf, pf, cf) = match left.partial_cmp(&right) {
            Some(std::cmp::Ordering::Equal) => (true, false, false),
            Some(std::cmp::Ordering::Less) => (false, false, true),
            Some(std::cmp::Ordering::Greater) => (false, false, false),
            None => (true, true, true),
        };
        flags.set(crate::Flags::ZF, zf);
        flags.set(crate::Flags::PF, pf);
        flags.set(crate::Flags::CF, cf);
    }

    pub fn examine(&mut self) {
        // FXAM reports the class of ST(0) from its tag: a register freed by
        // FFREE or vacated by a pop is Empty even while the stack as a whole
        // is non-empty.
        if self.st_top == 8 || !self.tags[self.st_offset(0)] {
            self.condition = (Status::C0 | Status::C3).bits();
            return;
        }

        let value = self.get(0);
        let mut condition = if value.is_nan() {
            Status::C0.bits()
        } else if value.is_infinite() {
            (Status::C2 | Status::C0).bits()
        } else if value == 0.0 {
            Status::C3.bits()
        } else if value.is_subnormal() {
            (Status::C3 | Status::C2).bits()
        } else {
            Status::C2.bits()
        };
        if value.is_sign_negative() {
            condition |= Status::C1.bits();
        }
        self.condition = condition;
    }

    #[inline]
    pub fn status(&self) -> u16 {
        // Our status register impl doesn't include st_top so include it here.
        self.condition | (self.st_top as u16 & 0b111) << 11
    }

    fn tag_word(&self) -> u16 {
        let mut tags = 0xffff;
        for physical in 0..8 {
            if !self.tags[physical] {
                continue;
            }
            let value = self.st[physical];
            let tag = if value == 0.0 {
                1
            } else if value.is_nan() || value.is_infinite() || value.is_subnormal() {
                2
            } else {
                0
            };
            tags = (tags & !(3 << (physical * 2))) | (tag << (physical * 2));
        }
        tags
    }

    pub fn store_env(&mut self, memory: &mut crate::Memory<'_>, addr: u32) {
        // Real hardware zeroes the reserved bytes of the 28-byte image;
        // leaving them stale would leak unrelated emulated memory.
        memory.write_bytes(addr, &[0u8; 28]);
        memory.write(addr, self.control);
        memory.write(addr.saturating_add(4), self.status());
        memory.write(addr.saturating_add(8), self.tag_word());
        memory.write(addr.saturating_add(12), 0u32);
        memory.write(addr.saturating_add(16), 0u16);
        memory.write(addr.saturating_add(18), 0u16);
        memory.write(addr.saturating_add(20), 0u32);
        memory.write(addr.saturating_add(24), 0u16);
        self.control |= 0x003f;
    }

    pub fn store_env16(&mut self, memory: &mut crate::Memory<'_>, addr: u32) {
        memory.write_bytes(addr, &[0u8; 14]);
        memory.write(addr, self.control);
        memory.write(addr.saturating_add(2), self.status());
        memory.write(addr.saturating_add(4), self.tag_word());
        memory.write(addr.saturating_add(6), 0u16);
        memory.write(addr.saturating_add(8), 0u16);
        memory.write(addr.saturating_add(10), 0u16);
        memory.write(addr.saturating_add(12), 0u16);
        self.control |= 0x003f;
    }

    fn load_status(&mut self, status: u16, tag: u16) {
        self.condition = status & (Status::C0 | Status::C1 | Status::C2 | Status::C3).bits();
        self.st_top = if tag == u16::MAX {
            8
        } else {
            ((status >> 11) & 0b111) as usize
        };
        for i in 0..8 {
            self.tags[i] = (tag >> (i * 2)) & 3 != 3;
        }
        self.cmp = if self.condition & Status::C3.bits() != 0 {
            std::cmp::Ordering::Equal
        } else if self.condition & Status::C0.bits() != 0 {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        };
    }

    pub fn load_env(&mut self, memory: &crate::Memory<'_>, addr: u32) {
        self.control = memory.read(addr);
        let status: u16 = memory.read(addr.saturating_add(4));
        let tag: u16 = memory.read(addr.saturating_add(8));
        self.load_status(status, tag);
    }

    pub fn load_env16(&mut self, memory: &crate::Memory<'_>, addr: u32) {
        self.control = memory.read(addr);
        let status: u16 = memory.read(addr.saturating_add(2));
        let tag: u16 = memory.read(addr.saturating_add(4));
        self.load_status(status, tag);
    }

    pub fn init(&mut self) {
        self.control = 0x037f;
        self.st_top = 8;
        self.tags = [false; 8];
        self.condition = 0;
        self.cmp = std::cmp::Ordering::Greater;
    }

    pub fn save(&mut self, memory: &mut crate::Memory<'_>, addr: u32) {
        self.store_env(memory, addr);
        for (index, value) in self.st.iter().enumerate() {
            memory.write(
                addr.saturating_add(28 + index as u32 * 10),
                F80::from_f64(*value),
            );
        }
        self.init();
    }

    pub fn save16(&mut self, memory: &mut crate::Memory<'_>, addr: u32) {
        self.store_env16(memory, addr);
        for (index, value) in self.st.iter().enumerate() {
            memory.write(
                addr.saturating_add(14 + index as u32 * 10),
                F80::from_f64(*value),
            );
        }
        self.init();
    }

    pub fn restore(&mut self, memory: &crate::Memory<'_>, addr: u32) {
        self.load_env(memory, addr);
        for (index, value) in self.st.iter_mut().enumerate() {
            *value = memory
                .read::<F80>(addr.saturating_add(28 + index as u32 * 10))
                .to_f64();
        }
    }

    pub fn restore16(&mut self, memory: &crate::Memory<'_>, addr: u32) {
        self.load_env16(memory, addr);
        for (index, value) in self.st.iter_mut().enumerate() {
            *value = memory
                .read::<F80>(addr.saturating_add(14 + index as u32 * 10))
                .to_f64();
        }
    }

    /// Abridged tag word used by FXSAVE: one bit per physical register, set
    /// where the register is non-empty.
    fn abridged_tag(&self) -> u8 {
        let mut tag = 0;
        for (i, &nonempty) in self.tags.iter().enumerate() {
            if nonempty {
                tag |= 1 << i;
            }
        }
        tag
    }

    /// FXSAVE writes a 512-byte image. Fields this model does not track
    /// (FOP, the exception pointers, MXCSR, and the XMM registers) are zeroed,
    /// matching the pointer fields in the 28-byte environment image.
    pub fn fxsave(&mut self, memory: &mut crate::Memory<'_>, addr: u32) {
        memory.write_bytes(addr, &[0u8; 512]);
        memory.write(addr, self.control);
        memory.write(addr.saturating_add(2), self.status());
        memory.write(addr.saturating_add(4), self.abridged_tag());
        for (index, value) in self.st.iter().enumerate() {
            memory.write(
                addr.saturating_add(32 + index as u32 * 16),
                F80::from_f64(*value),
            );
        }
    }

    /// FXRSTOR restores the fields this model tracks from the 512-byte image.
    /// The unmodeled XMM registers and MXCSR are ignored.
    pub fn fxrstor(&mut self, memory: &crate::Memory<'_>, addr: u32) {
        self.control = memory.read(addr);
        let status: u16 = memory.read(addr.saturating_add(2));
        let abridged: u8 = memory.read(addr.saturating_add(4));
        // Expand the abridged tag bits into the full tag word's empty/valid
        // encoding so load_status can detect an all-empty stack.
        let mut tag = u16::MAX;
        for i in 0..8 {
            if abridged & (1 << i) != 0 {
                tag &= !(3 << (i * 2));
            }
        }
        self.load_status(status, tag);
        for (index, value) in self.st.iter_mut().enumerate() {
            *value = memory
                .read::<F80>(addr.saturating_add(32 + index as u32 * 16))
                .to_f64();
        }
    }

    pub fn round(&self, val: f64) -> f64 {
        match (self.control >> 10) & 0b11 {
            0 => val.round_ties_even(),
            1 => val.floor(),
            2 => val.ceil(),
            3 => val.trunc(),
            _ => unreachable!(),
        }
    }

    /// Truncation toward zero, used by FISTTP regardless of the control word.
    pub fn truncate(&self, val: f64) -> f64 {
        val.trunc()
    }

    /// Convert ST(0) to a `bits`-wide signed integer for the FIST family:
    /// `truncate` picks FISTTP's truncation over the rounding-control field,
    /// and a NaN or out-of-range input produces the integer-indefinite
    /// value (the sign bit alone), not Rust `as` semantics.
    pub fn to_int(self, val: f64, truncate: bool, bits: u32) -> u64 {
        let f = if truncate {
            val.trunc()
        } else {
            self.round(val)
        };
        let max = 2f64.powi(bits as i32 - 1);
        // NaN fails the containment test too, which is what we want.
        if !(-max..max).contains(&f) {
            return 1u64 << (bits - 1);
        }
        (f as i64 as u64)
            & if bits == 64 {
                u64::MAX
            } else {
                (1u64 << bits) - 1
            }
    }
}

#[cfg(test)]
mod tests {
    use super::{F80, FPU, Status};

    #[test]
    fn fxam_sets_x87_condition_codes() {
        let condition_mask = (Status::C0 | Status::C1 | Status::C2 | Status::C3).bits();
        for (value, expected) in [
            (-2.0, Status::C1 | Status::C2),
            (0.0, Status::C3),
            (-0.0, Status::C1 | Status::C3),
            (f64::INFINITY, Status::C2 | Status::C0),
            (f64::MIN_POSITIVE / 2.0, Status::C3 | Status::C2),
            (f64::NAN, Status::C0),
        ] {
            let mut fpu = FPU::default();
            fpu.push(value);
            fpu.examine();
            assert_eq!(fpu.status() & condition_mask, expected.bits());
        }
    }

    #[test]
    fn st0_handles_an_empty_stack_without_indexing_past_registers() {
        let mut fpu = FPU::default();
        assert_eq!(*fpu.st0(), 0.0);
    }

    #[test]
    fn fxam_marks_an_empty_stack() {
        let mut fpu = FPU::default();
        fpu.examine();

        assert_eq!(
            fpu.status() & (Status::C0 | Status::C1 | Status::C2 | Status::C3).bits(),
            (Status::C0 | Status::C3).bits()
        );
    }

    #[test]
    fn fxam_reports_an_empty_tag_on_a_nonempty_stack() {
        let mut fpu = FPU::default();
        fpu.push(1.0);
        fpu.push(2.0);

        // FFREE ST(0): the stack still holds ST(1), but ST(0)'s tag is empty.
        fpu.ffree(0);
        fpu.examine();
        assert_eq!(
            fpu.status() & (Status::C0 | Status::C1 | Status::C2 | Status::C3).bits(),
            (Status::C0 | Status::C3).bits()
        );
    }

    #[test]
    fn fcom_marks_nan_as_unordered() {
        let mut fpu = FPU::default();
        fpu.compare(f64::NAN, 1.0);

        let unordered = (Status::C0 | Status::C2 | Status::C3).bits();
        assert_eq!(fpu.status() & unordered, unordered);
    }

    #[test]
    fn f80_round_trips_f64_values() {
        for value in [
            0.0,
            -0.0,
            f64::from_bits(1),
            -f64::from_bits(1),
            1.0,
            -2.5,
            f64::MIN_POSITIVE,
            f64::MAX,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            assert_eq!(F80::from_f64(value).to_f64().to_bits(), value.to_bits());
        }
    }

    #[test]
    fn f80_preserves_nan() {
        assert!(F80::from_f64(f64::NAN).to_f64().is_nan());
    }

    #[test]
    fn f80_has_x87_memory_size() {
        assert_eq!(std::mem::size_of::<F80>(), 10);
    }

    #[test]
    fn fninit_resets_status_and_stack() {
        let mut fpu = FPU::default();
        fpu.push(1.0);
        fpu.set_cmp(std::cmp::Ordering::Less);
        fpu.init();

        assert_eq!(fpu.status(), 0);
        assert_eq!(fpu.st_top, 8);
        assert_eq!(fpu.control, 0x037f);
    }

    #[test]
    fn frndint_uses_the_x87_rounding_control() {
        let mut fpu = FPU::default();
        assert_eq!(fpu.round(1.5), 2.0);
        assert_eq!(fpu.round(-1.5), -2.0);

        fpu.control = (fpu.control & !0x0c00) | 0x0400;
        assert_eq!(fpu.round(1.9), 1.0);
        assert_eq!(fpu.round(-1.1), -2.0);

        fpu.control = (fpu.control & !0x0c00) | 0x0800;
        assert_eq!(fpu.round(1.1), 2.0);
        assert_eq!(fpu.round(-1.9), -1.0);

        fpu.control = (fpu.control & !0x0c00) | 0x0c00;
        assert_eq!(fpu.round(1.9), 1.0);
        assert_eq!(fpu.round(-1.9), -1.0);
    }

    #[test]
    fn to_int_honors_rc_truncate_and_indefinite() {
        let mut fpu = FPU::default();
        // RC=round-to-nearest-even: ties go to the even neighbor.
        assert_eq!(fpu.to_int(2.5, false, 32), 2);
        assert_eq!(fpu.to_int(3.5, false, 32), 4);
        // Truncation (FISTTP) drops the fraction regardless of RC.
        fpu.control = (fpu.control & !(0b11 << 10)) | (0b01 << 10); // round down
        assert_eq!(fpu.to_int(-1.1, true, 32), (-1i32) as u32 as u64);
        assert_eq!(fpu.to_int(-1.1, false, 32), (-2i32) as u32 as u64);
        // NaN and out-of-range values produce the integer-indefinite
        // value for the target width.
        assert_eq!(fpu.to_int(f64::NAN, false, 32), 0x8000_0000);
        assert_eq!(fpu.to_int(f64::INFINITY, false, 16), 0x8000);
        assert_eq!(fpu.to_int(2147483648.0, false, 32), 0x8000_0000);
        assert_eq!(fpu.to_int(40000.0, true, 16), 0x8000);
        // i64 width masks to the full width.
        assert_eq!(fpu.to_int(-5.0, true, 64), (-5i64) as u64);
    }

    #[test]
    fn fisttp_truncates_toward_zero() {
        let fpu = FPU::default();
        assert_eq!(fpu.truncate(1.9), 1.0);
        assert_eq!(fpu.truncate(-1.9), -1.0);
        assert_eq!(fpu.truncate(1.1), 1.0);
        assert_eq!(fpu.truncate(-1.1), -1.0);
    }

    #[test]
    fn fbld_and_bstp_round_trip_bcd() {
        let mut memory = crate::Memory::leak_new(0x100);
        let mut fpu = FPU::default();

        // 1234 as packed BCD little-endian, positive: bytes 0..8 digits, byte 9 sign.
        // 1234 => 0x12 0x34 in little-endian packed form.
        let mut bcd = [0u8; 10];
        bcd[0] = 0x34; // low: 4, high: 3
        bcd[1] = 0x12; // low: 2, high: 1
        bcd[9] = 0x00; // positive
        memory.bytes[0x20..0x2a].copy_from_slice(&bcd);

        fpu.bld(&memory, 0x20);
        assert_eq!(fpu.get(0), 1234.0);

        fpu.bstp(&mut memory, 0x30);
        assert_eq!(&memory.bytes[0x30..0x3a], bcd);
    }

    #[test]
    fn fbld_handles_negative_and_out_of_range() {
        let memory = crate::Memory::leak_new(0x100);
        let mut fpu = FPU::default();

        // -56 => 0x56 with sign bit.
        let mut bcd = [0u8; 10];
        bcd[0] = 0x56;
        bcd[9] = 0x80;
        memory.bytes[0x20..0x2a].copy_from_slice(&bcd);
        fpu.bld(&memory, 0x20);
        assert_eq!(fpu.get(0), -56.0);

        // Out-of-range read returns 0.
        fpu.bld(&memory, 0x1000);
        assert_eq!(fpu.get(0), 0.0);
    }

    #[test]
    fn fbstp_stores_indefinite_for_non_finite_and_too_large_values() {
        let mut memory = crate::Memory::leak_new(0x100);
        let mut fpu = FPU::default();

        // Values that do not fit in 18 packed BCD digits — whether finite
        // or not — produce the all-0xff indefinite encoding.
        for val in [f64::NAN, f64::INFINITY, 2.0e18, -2.0e18] {
            memory.bytes[0x30..0x3a].fill(0);
            fpu.push(val);
            fpu.bstp(&mut memory, 0x30);
            assert_eq!(
                &memory.bytes[0x30..0x3a],
                &[0xff; 10],
                "value {val} should store indefinite"
            );
        }

        // 1e18 is already too large for the 18-digit field.
        memory.bytes[0x30..0x3a].fill(0);
        fpu.push(1.0e18);
        fpu.bstp(&mut memory, 0x30);
        assert_eq!(&memory.bytes[0x30..0x3a], &[0xff; 10]);

        // A comfortably in-range value still encodes normally: 42.
        memory.bytes[0x30..0x3a].fill(0);
        fpu.push(42.0);
        fpu.bstp(&mut memory, 0x30);
        let mut expected = [0u8; 10];
        expected[0] = 0x42;
        assert_eq!(&memory.bytes[0x30..0x3a], &expected);
    }

    #[test]
    fn bstp_out_of_bounds_does_not_panic() {
        let mut memory = crate::Memory::leak_new(0x100);
        let mut fpu = FPU::default();

        // An out-of-bounds store logs and returns without touching the
        // dummy sink; the FPU still pops, matching the instruction's
        // side-effect behavior for masked/unlogged addresses.
        fpu.push(42.0);
        fpu.bstp(&mut memory, 0x1000);
        assert_eq!(fpu.st_top, 8);
    }

    #[test]
    fn fxtract_decomposes_magnitude_and_significand() {
        let mut fpu = FPU::default();
        fpu.push(6.0); // 1.5 * 2^2
        fpu.extract();
        assert!((fpu.get(0) - 1.5).abs() < 1e-15);
        assert_eq!(fpu.get(1), 2.0);

        fpu.init();
        fpu.push(-12.0); // -1.5 * 2^3
        fpu.extract();
        assert!((fpu.get(0) - -1.5).abs() < 1e-15);
        assert_eq!(fpu.get(1), 3.0);

        fpu.init();
        fpu.push(0.0);
        fpu.extract();
        assert_eq!(fpu.get(0), 0.0);
        assert_eq!(fpu.get(1), 0.0);
    }

    #[test]
    fn fxtract_keeps_the_significand_in_range_near_powers_of_two() {
        let mut fpu = FPU::default();
        // Just below 2^-1022 (the largest subnormal): the naive
        // log2().floor() rounds to -1022 and produces a significand
        // below 1.0; the field-exact exponent is -1023.
        fpu.push(2.225073858507201e-308);
        fpu.extract();
        assert_eq!(fpu.get(1), -1023.0);
        let sig = fpu.get(0);
        assert!((1.0..2.0).contains(&sig), "sig {sig} out of range");

        fpu.init();
        // The smallest subnormal has exponent -1074 and significand 1.0.
        fpu.push(f64::from_bits(1));
        fpu.extract();
        assert_eq!(fpu.get(1), -1074.0);
        assert_eq!(fpu.get(0), 1.0);

        fpu.init();
        // Just below 2.0: exponent 0, significand 1.999... not 0.999...
        fpu.push(1.9999999999999998);
        fpu.extract();
        assert_eq!(fpu.get(1), 0.0);
        assert!((1.0..2.0).contains(&fpu.get(0)));
    }

    #[test]
    fn fsave_and_frstor_round_trip_state() {
        let mut memory = crate::Memory::leak_new(0x2000);
        let mut fpu = FPU {
            control: 0x027f,
            ..Default::default()
        };
        fpu.push(1.25);
        fpu.push(-2.5);
        fpu.set_cmp(std::cmp::Ordering::Less);
        fpu.save(&mut memory, 0x1000);

        assert_eq!(fpu.st_top, 8);
        assert_eq!(fpu.control, 0x037f);
        assert_eq!(fpu.condition, 0);

        fpu.restore(&memory, 0x1000);
        assert_eq!(fpu.control, 0x027f);
        assert_eq!(fpu.get(0), -2.5);
        assert_eq!(fpu.get(1), 1.25);
        assert_eq!(fpu.condition, Status::C0.bits());
    }

    #[test]
    fn fxsave_and_fxrstor_round_trip_state() {
        let mut memory = crate::Memory::leak_new(0x2000);
        let mut fpu = FPU {
            control: 0x027f,
            ..Default::default()
        };
        fpu.push(1.25);
        fpu.push(-2.5);
        fpu.set_cmp(std::cmp::Ordering::Less);
        fpu.fxsave(&mut memory, 0x1000);

        // FXSAVE does not reset the unit, and untracked fields stay zero.
        assert_eq!(fpu.control, 0x027f);
        assert_eq!(memory.read::<u16>(0x1000), 0x027f);
        assert_eq!(memory.read::<u16>(0x1002), 6 << 11 | Status::C0.bits());
        assert_eq!(memory.read::<u8>(0x1004), 0b1100_0000);
        assert_eq!(memory.read::<u32>(0x1008), 0);
        assert_eq!(memory.read::<u32>(0x1018), 0);

        let mut other = FPU::default();
        other.fxrstor(&memory, 0x1000);
        assert_eq!(other.control, 0x027f);
        assert_eq!(other.st_top, 6);
        assert_eq!(other.get(0), -2.5);
        assert_eq!(other.get(1), 1.25);
        assert_eq!(other.condition, Status::C0.bits());
    }

    #[test]
    fn fxrstor_marks_an_all_zero_tag_word_empty() {
        let mut memory = crate::Memory::leak_new(0x2000);
        let mut fpu = FPU::default();
        fpu.fxsave(&mut memory, 0x1000);

        let mut other = FPU::default();
        other.push(1.0);
        other.fxrstor(&memory, 0x1000);
        assert_eq!(other.st_top, 8);
    }

    #[test]
    fn fxsave_out_of_bounds_does_not_panic() {
        let mut memory = crate::Memory::leak_new(0x1000);
        let mut fpu = FPU::default();
        fpu.push(1.0);
        // The 512-byte image starts at the top of the allocation and runs past
        // the end; the previous direct-index implementation would silently fill
        // an empty dummy slice, and now write_bytes logs and returns.
        fpu.fxsave(&mut memory, 0x1000);
    }

    #[test]
    fn ffree_marks_a_register_empty_without_moving_top() {
        let mut memory = crate::Memory::leak_new(0x2000);
        let mut fpu = FPU::default();
        fpu.push(1.0);
        fpu.push(2.0);

        fpu.ffree(1);
        fpu.store_env(&mut memory, 0x1000);

        // Physical slot 6 stays valid; the freed st(1) in slot 7 is empty.
        assert_eq!(memory.read::<u16>(0x1008), 0xcfff);
        assert_eq!(fpu.st_top, 6);
    }

    #[test]
    fn ffreep_marks_empty_and_pops() {
        let mut fpu = FPU::default();
        fpu.push(1.0);
        fpu.push(2.0);

        fpu.ffreep(1);

        assert_eq!(fpu.st_top, 7);
        assert!(fpu.tags.iter().all(|&nonempty| !nonempty));
    }

    #[test]
    fn fincstp_moves_top_without_changing_tags() {
        let mut fpu = FPU::default();
        fpu.push(1.0);

        fpu.inc_top();

        // TOP is a mod-8 ring: 7 wraps to 0 rather than sticking at the
        // empty sentinel. Register contents and tags stay put.
        assert_eq!(fpu.st_top, 0);
        assert!(fpu.tags[7]);
    }

    #[test]
    fn fincstp_fdecstp_wrap_top_mod_eight() {
        let mut fpu = FPU::default();

        // Empty (TOP aliasing 0): FINCSTP -> 1, FDECSTP -> 7.
        fpu.inc_top();
        assert_eq!(fpu.st_top, 1);
        fpu.dec_top();
        assert_eq!(fpu.st_top, 0);
        fpu.dec_top();
        assert_eq!(fpu.st_top, 7);

        // The moved TOP points at real registers again, not the sentinel.
        fpu.push(2.0);
        assert_eq!(fpu.st_top, 6);
        assert_eq!(fpu.get(0), 2.0);
    }

    #[test]
    fn frstor_preserves_an_empty_stack() {
        let mut memory = crate::Memory::leak_new(0x2000);
        let mut fpu = FPU::default();
        fpu.save(&mut memory, 0x1000);
        fpu.restore(&memory, 0x1000);

        assert_eq!(fpu.st_top, 8);
    }

    #[test]
    fn real_mode_fsave_uses_the_14_byte_environment() {
        let mut memory = crate::Memory::leak_new(0x2000);
        let mut fpu = FPU {
            control: 0x027f,
            ..Default::default()
        };
        fpu.push(1.25);
        fpu.push(-2.5);
        fpu.set_cmp(std::cmp::Ordering::Less);

        fpu.save16(&mut memory, 0x1000);

        assert_eq!(memory.read::<u16>(0x1000), 0x027f);
        assert_eq!(memory.read::<u16>(0x1002), 6 << 11 | Status::C0.bits());
        assert_eq!(memory.read::<u16>(0x1004), 0x0fff);
        assert_eq!(fpu.st_top, 8);

        fpu.restore16(&memory, 0x1000);
        assert_eq!(fpu.get(0), -2.5);
        assert_eq!(fpu.get(1), 1.25);
        assert_eq!(fpu.condition, Status::C0.bits());
    }

    #[test]
    fn fsave_marks_subnormal_values_as_special() {
        let mut memory = crate::Memory::leak_new(0x2000);
        let mut fpu = FPU::default();
        fpu.push(f64::MIN_POSITIVE / 2.0);
        fpu.store_env(&mut memory, 0x1000);

        assert_eq!(memory.read::<u16>(0x1008), 0xbfff);
    }

    #[test]
    fn fsave_masks_exceptions_after_saving_control_word() {
        let mut memory = crate::Memory::leak_new(0x2000);
        let mut fpu = FPU {
            control: 0,
            ..Default::default()
        };

        fpu.store_env(&mut memory, 0x1000);

        assert_eq!(memory.read::<u16>(0x1000), 0);
        assert_eq!(fpu.control & 0x003f, 0x003f);
    }

    #[test]
    fn compare_flags_reports_through_eflags() {
        use crate::Flags;
        let fpu = FPU::default();
        let mut flags = Flags::empty();

        fpu.compare_flags(1.0, 2.0, &mut flags);
        assert_eq!(flags, Flags::CF);

        fpu.compare_flags(2.0, 2.0, &mut flags);
        assert_eq!(flags, Flags::ZF);

        fpu.compare_flags(3.0, 2.0, &mut flags);
        assert_eq!(flags, Flags::empty());

        fpu.compare_flags(f64::NAN, 2.0, &mut flags);
        assert_eq!(flags, Flags::ZF | Flags::PF | Flags::CF);
    }
}
