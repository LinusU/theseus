pub trait Int:
    num_traits::PrimInt + num_traits::ops::overflowing::OverflowingSub + num_traits::WrappingAdd
{
    /// Bit width of the integer type. An associated const rather than a
    /// method: a concrete `fn bits()` in the runtime crate compiles to an
    /// out-of-line call when instantiated from generated code.
    const BITS: usize;

    fn low_byte(&self) -> u8;

    fn high_bit(&self) -> Self {
        *self >> (Self::BITS - 1)
    }
}

impl Int for u64 {
    const BITS: usize = 64;
    #[inline]
    fn low_byte(&self) -> u8 {
        *self as u8
    }
}

impl Int for u32 {
    const BITS: usize = 32;
    #[inline]
    fn low_byte(&self) -> u8 {
        *self as u8
    }
}

impl Int for u16 {
    const BITS: usize = 16;
    #[inline]
    fn low_byte(&self) -> u8 {
        *self as u8
    }
}

impl Int for u8 {
    const BITS: usize = 8;
    #[inline]
    fn low_byte(&self) -> u8 {
        *self
    }
}
