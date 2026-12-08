//! FPU registers.

use bitflags::bitflags;

bitflags! {
    #[derive(Clone, Copy)]
    pub struct Status: u16 {
        const C3 = 1 << 14;
        const C2 = 1 << 10;
        const C1 = 1 << 9;
        const C0 = 1 << 8;
    }
}

pub struct FPU {
    /// FPU ST0 through ST7 registers.
    pub st: [f64; 8],
    /// Index of top of FPU stack; 8 when stack empty.
    pub st_top: usize,
    /// The result of the last fcom, used to generate the status word.
    /// None is unordered: one of the operands was a NaN.
    pub cmp: Option<std::cmp::Ordering>,
    condition: Option<Status>,
    /// Control word, as managed by fldcw/fnstcw. Explicit rounding operations
    /// use its rounding control field.
    pub control: u16,
}

impl Default for FPU {
    fn default() -> Self {
        Self {
            st: [0.; 8],
            st_top: 8,
            cmp: Some(std::cmp::Ordering::Equal),
            condition: None,
            control: 0x037f,
        }
    }
}

impl FPU {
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
    pub fn st0(&mut self) -> &mut f64 {
        &mut self.st[self.st_top]
    }

    pub fn push(&mut self, val: f64) {
        if self.st_top == 0 {
            Self::exception("fpu stack overflow");
            return;
        }
        self.st_top -= 1;
        self.st[self.st_top] = val;
    }

    pub fn pop(&mut self) {
        if self.st_top == 8 {
            Self::exception("fpu stack underflow");
            return;
        }
        self.st_top += 1;
    }

    /// Index in self.st for a given ST0, ST1 etc reg.
    fn st_offset(&self, ofs: usize) -> usize {
        let new = self.st_top + ofs;
        if new >= 8 {
            Self::exception("fpu stack underflow");
            return 7;
        }
        new
    }

    pub fn swap(&mut self, o1: usize, o2: usize) {
        let o1 = self.st_offset(o1);
        let o2 = self.st_offset(o2);
        self.st.swap(o1, o2);
    }

    pub fn get(&self, ofs: usize) -> f64 {
        self.st[self.st_offset(ofs)]
    }

    pub fn set(&mut self, ofs: usize, val: f64) {
        self.st[self.st_offset(ofs)] = val;
    }

    pub fn compare(&mut self, lhs: f64, rhs: f64) {
        self.cmp = lhs.partial_cmp(&rhs);
        self.condition = None;
    }

    pub fn examine(&mut self) {
        use std::num::FpCategory;
        let flags = if let Some(&value) = self.st.get(self.st_top) {
            let class = match value.classify() {
                FpCategory::Nan => Status::C0,
                FpCategory::Infinite => Status::C2 | Status::C0,
                FpCategory::Zero => Status::C3,
                FpCategory::Subnormal => Status::C3 | Status::C2,
                FpCategory::Normal => Status::C2,
            };
            if value.is_sign_negative() {
                class | Status::C1
            } else {
                class
            }
        } else {
            Status::C3 | Status::C0
        };
        self.condition = Some(flags);
    }

    pub fn status(&self) -> u16 {
        let status = match self.cmp {
            Some(std::cmp::Ordering::Less) => Status::C0,
            Some(std::cmp::Ordering::Equal) => Status::C3,
            Some(std::cmp::Ordering::Greater) => Status::empty(),
            // Unordered sets all three. After fnstsw/sahf, C2 lands in PF,
            // which is what the jp following a float compare tests for.
            None => Status::C0 | Status::C2 | Status::C3,
        };
        // Our status register impl doesn't include st_top so include it here.
        let mut status = self.condition.unwrap_or(status).bits();
        status |= (self.st_top as u16 & 0b111) << 11;
        status
    }

    /// Convert a guest extended-precision operand to the runtime's f64 stack format.
    pub fn push_extended(&mut self, bytes: [u8; 10]) {
        self.push(decode_extended(bytes));
    }

    pub fn extended_top(&self) -> [u8; 10] {
        encode_extended(self.get(0))
    }

    pub fn round(&self, val: f64) -> f64 {
        match (self.control >> 10) & 3 {
            0 => val.round_ties_even(),
            1 => val.floor(),
            2 => val.ceil(),
            _ => val.trunc(),
        }
    }

    pub fn partial_remainder(&mut self) {
        let dividend = self.get(0);
        let divisor = self.get(1);
        self.condition = Some(Status::empty());
        if !dividend.is_finite() || !divisor.is_finite() || divisor == 0.0 || dividend == 0.0 {
            self.set(0, dividend % divisor);
            return;
        }
        let difference = libm::ilogb(dividend) - libm::ilogb(divisor);
        if difference >= 64 {
            let modulus = libm::scalbn(divisor, difference - 32);
            self.set(0, dividend % modulus);
            self.condition = Some(Status::C2);
            return;
        }
        let (nearest_remainder, nearest_quotient) = libm::remquo(dividend.abs(), divisor.abs());
        // remquo rounds to nearest. A negative remainder for positive operands
        // means it rounded up, so subtract one for the truncating quotient.
        let mut quotient = (nearest_quotient - i32::from(nearest_remainder < 0.0)) & 7;
        if dividend.is_sign_negative() != divisor.is_sign_negative() {
            quotient = (-quotient) & 7;
        }
        let mut status = Status::empty();
        status.set(Status::C0, quotient & 4 != 0);
        status.set(Status::C3, quotient & 2 != 0);
        status.set(Status::C1, quotient & 1 != 0);
        self.condition = Some(status);
        self.set(0, dividend % divisor);
    }

    pub fn partial_tangent(&mut self) {
        let angle = self.get(0);
        let out_of_range = angle.is_finite() && angle.abs() >= (1u64 << 63) as f64;
        self.condition = Some(if out_of_range {
            Status::C2
        } else {
            Status::empty()
        });
        if !out_of_range {
            self.set(0, angle.tan());
            self.push(1.0);
        }
    }

    pub fn scale(&mut self) {
        let value = self.get(0);
        let exponent = self.get(1);
        let scaled = if exponent.is_finite() {
            libm::scalbn(value, exponent as i32)
        } else {
            value * exponent.exp2()
        };
        self.set(0, scaled);
    }
}

const EXTENDED_BIAS: i32 = 16_383;
const EXTENDED_INTEGER_BIT: u64 = 1 << 63;
const DOUBLE_FRACTION_MASK: u64 = (1 << 52) - 1;

fn decode_extended(bytes: [u8; 10]) -> f64 {
    let significand = u64::from_le_bytes(bytes[..8].try_into().unwrap());
    let header = u16::from_le_bytes([bytes[8], bytes[9]]);
    let exponent = i32::from(header & 0x7fff);
    let magnitude = match exponent {
        0 => 0.0, // Even an extended pseudo-denormal is below binary64 range.
        0x7fff if significand == EXTENDED_INTEGER_BIT => f64::INFINITY,
        0x7fff => {
            let payload = (significand >> 11) & DOUBLE_FRACTION_MASK;
            f64::from_bits(f64::NAN.to_bits() | payload)
        }
        _ if significand & EXTENDED_INTEGER_BIT == 0 => f64::NAN,
        _ => {
            let exponent = exponent - EXTENDED_BIAS;
            if exponent > 1023 {
                f64::INFINITY
            } else if exponent >= -1022 {
                let scale = f64::from_bits(((exponent + 1023) as u64) << 52);
                (significand as f64 / EXTENDED_INTEGER_BIT as f64) * scale
            } else {
                // Round directly to the binary64 subnormal unit to avoid
                // rounding once as a normal value and again on underflow.
                let shift = -exponent - 1011;
                let rounded = match shift {
                    64 => u64::from(significand > EXTENDED_INTEGER_BIT),
                    65.. => 0,
                    _ => {
                        let quotient = significand >> shift;
                        let remainder = significand - (quotient << shift);
                        let halfway = 1 << (shift - 1);
                        quotient
                            + u64::from(
                                remainder > halfway || (remainder == halfway && quotient & 1 != 0),
                            )
                    }
                };
                f64::from_bits(rounded)
            }
        }
    };
    f64::from_bits(magnitude.to_bits() | (u64::from(header >> 15) << 63))
}

fn encode_extended(value: f64) -> [u8; 10] {
    let bits = value.to_bits();
    let sign = (bits >> 63) as u16;
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & DOUBLE_FRACTION_MASK;
    let (exponent, significand) = match exponent {
        0 if fraction == 0 => (0, 0),
        0 => {
            let shift = fraction.leading_zeros();
            (EXTENDED_BIAS + 63 - 1074 - shift as i32, fraction << shift)
        }
        0x7ff => (0x7fff, EXTENDED_INTEGER_BIT | (fraction << 11)),
        _ => (
            exponent + EXTENDED_BIAS - 1023,
            EXTENDED_INTEGER_BIT | (fraction << 11),
        ),
    };
    let mut bytes = [0; 10];
    bytes[..8].copy_from_slice(&significand.to_le_bytes());
    bytes[8..].copy_from_slice(&((sign << 15) | exponent as u16).to_le_bytes());
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Flags;

    fn condition_codes(fpu: &FPU) -> u16 {
        fpu.status() & Status::all().bits()
    }

    #[test]
    fn extended_memory_format_round_trips_binary64_values() {
        let values = [
            0.0,
            -0.0,
            std::f64::consts::PI,
            f64::MAX,
            f64::MIN_POSITIVE,
            f64::from_bits(1),
            f64::from_bits(DOUBLE_FRACTION_MASK),
            f64::INFINITY,
            f64::NEG_INFINITY,
        ];
        for value in values {
            assert_eq!(
                decode_extended(encode_extended(value)).to_bits(),
                value.to_bits()
            );
        }
        assert_eq!(
            encode_extended(1.0),
            [0, 0, 0, 0, 0, 0, 0, 0x80, 0xff, 0x3f]
        );
        assert!(decode_extended(encode_extended(f64::NAN)).is_nan());
        let extended_pi = [0x35, 0xc2, 0x68, 0x21, 0xa2, 0xda, 0x0f, 0xc9, 0, 0x40];
        assert_eq!(decode_extended(extended_pi), std::f64::consts::PI);
    }

    #[test]
    fn compare_condition_codes() {
        let mut fpu = FPU::default();
        fpu.cmp = 1.0f64.partial_cmp(&2.0);
        assert_eq!(condition_codes(&fpu), Status::C0.bits());
        fpu.cmp = 2.0f64.partial_cmp(&2.0);
        assert_eq!(condition_codes(&fpu), Status::C3.bits());
        fpu.cmp = 2.0f64.partial_cmp(&1.0);
        assert_eq!(condition_codes(&fpu), 0);
        fpu.cmp = f64::NAN.partial_cmp(&1.0);
        assert_eq!(
            condition_codes(&fpu),
            (Status::C0 | Status::C2 | Status::C3).bits()
        );
    }

    #[test]
    fn partial_remainder_replaces_operand_classification() {
        let mut fpu = FPU::default();
        fpu.push(2.0);
        fpu.push(11.5);
        fpu.examine();
        assert_eq!(condition_codes(&fpu), Status::C2.bits());
        fpu.partial_remainder();
        assert_eq!(condition_codes(&fpu), (Status::C0 | Status::C1).bits());
        assert_eq!(fpu.get(0), 1.5);
        assert_eq!(fpu.get(1), 2.0);

        fpu.set(0, 2.0f64.powi(100));
        fpu.set(1, 3.0);
        fpu.partial_remainder();
        assert_ne!(condition_codes(&fpu) & Status::C2.bits(), 0);
        for _ in 0..3 {
            fpu.partial_remainder();
            if condition_codes(&fpu) & Status::C2.bits() == 0 {
                break;
            }
        }
        assert_eq!(condition_codes(&fpu) & Status::C2.bits(), 0);
        assert_eq!(fpu.get(0), 1.0);
    }

    #[test]
    fn partial_tangent_preserves_the_stack_on_range_error() {
        let mut fpu = FPU::default();
        let too_large = (1u64 << 63) as f64;
        fpu.push(too_large);
        fpu.partial_tangent();
        assert_eq!(fpu.st_top, 7);
        assert_eq!(fpu.get(0), too_large);
        assert_ne!(fpu.status() & Status::C2.bits(), 0);

        fpu.set(0, std::f64::consts::FRAC_PI_4);
        fpu.partial_tangent();
        assert_eq!(fpu.st_top, 6);
        assert_eq!(fpu.get(0), 1.0);
        assert!((fpu.get(1) - 1.0).abs() <= f64::EPSILON);
        assert_eq!(fpu.status() & Status::C2.bits(), 0);
    }

    #[test]
    fn examine_classifies_values_without_changing_the_stack() {
        let mut fpu = FPU::default();
        fpu.examine();
        assert_eq!(condition_codes(&fpu), (Status::C3 | Status::C0).bits());
        let cases = [
            (-0.0, Status::C3 | Status::C1),
            (1.0, Status::C2),
            (f64::NEG_INFINITY, Status::C2 | Status::C1 | Status::C0),
            (f64::NAN, Status::C0),
            (f64::from_bits(1), Status::C3 | Status::C2),
        ];
        for (value, expected) in cases {
            fpu.push(value);
            fpu.examine();
            assert_eq!(condition_codes(&fpu), expected.bits());
            assert_eq!(fpu.get(0).to_bits(), value.to_bits());
            assert_eq!(fpu.st_top, 7);
            fpu.pop();
        }
        fpu.compare(1.0, 1.0);
        assert_eq!(condition_codes(&fpu), Status::C3.bits());
    }

    #[test]
    fn unordered_reaches_parity_flag() {
        // fnstsw ax; sahf copies the high byte of the status word into flags.
        let mut fpu = FPU::default();
        fpu.cmp = 1.0f64.partial_cmp(&1.0);
        let ah = (fpu.status() >> 8) as u32;
        assert!(!Flags::from_bits_retain(ah).contains(Flags::PF));
        fpu.cmp = f64::NAN.partial_cmp(&1.0);
        let ah = (fpu.status() >> 8) as u32;
        assert!(Flags::from_bits_retain(ah).contains(Flags::PF));
    }
}
