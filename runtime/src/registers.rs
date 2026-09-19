/// `Copy` so generated blocks can snapshot the whole register file into
/// a `let mut __r = ctx.cpu.regs;` local — plain locals can't be aliased
/// by guest stores, so LLVM keeps the hot fields in registers instead of
/// reloading `ctx.cpu.regs.*` after every `__mem` access.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Regs {
    pub eax: u32,
    pub ecx: u32,
    pub edx: u32,
    pub ebx: u32,

    pub esi: u32,
    pub edi: u32,
    pub esp: u32,
    pub ebp: u32,

    /// Segment registers, only used in 16-bit mode.
    pub cs: u16,
    pub ds: u16,
    pub es: u16,
    pub fs: u16,
    pub gs: u16,
    pub ss: u16,

    /// The flat address for fs-relative accesses, only used in 32-bit mode.
    pub fs_base: u32,
    /// eip, only occasionally set by tracing
    pub eip_context: u32,
}

impl Regs {
    pub const fn default() -> Regs {
        Regs {
            eax: 0,
            ecx: 0,
            edx: 0,
            ebx: 0,

            esi: 0,
            edi: 0,
            esp: 0,
            ebp: 0,

            cs: 0,
            ds: 0,
            es: 0,
            fs: 0,
            gs: 0,
            ss: 0,

            fs_base: 0, // set when initializing process
            eip_context: 0,
        }
    }

    #[inline]
    pub fn get_ax(&self) -> u16 {
        self.eax as u16
    }
    #[inline]
    pub fn get_cx(&self) -> u16 {
        self.ecx as u16
    }
    #[inline]
    pub fn get_dx(&self) -> u16 {
        self.edx as u16
    }
    #[inline]
    pub fn get_bx(&self) -> u16 {
        self.ebx as u16
    }
    #[inline]
    pub fn get_si(&self) -> u16 {
        self.esi as u16
    }
    #[inline]
    pub fn get_di(&self) -> u16 {
        self.edi as u16
    }
    #[inline]
    pub fn get_sp(&self) -> u16 {
        self.esp as u16
    }
    #[inline]
    pub fn get_bp(&self) -> u16 {
        self.ebp as u16
    }

    #[inline]
    pub fn set_ax(&mut self, val: u16) {
        self.eax = (self.eax & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_cx(&mut self, val: u16) {
        self.ecx = (self.ecx & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_dx(&mut self, val: u16) {
        self.edx = (self.edx & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_bx(&mut self, val: u16) {
        self.ebx = (self.ebx & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_si(&mut self, val: u16) {
        self.esi = (self.esi & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_di(&mut self, val: u16) {
        self.edi = (self.edi & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_sp(&mut self, val: u16) {
        self.esp = (self.esp & 0xFFFF_0000) | (val as u32);
    }
    #[inline]
    pub fn set_bp(&mut self, val: u16) {
        self.ebp = (self.ebp & 0xFFFF_0000) | (val as u32);
    }

    #[inline]
    pub fn get_cs(&self) -> u16 {
        self.cs
    }
    #[inline]
    pub fn get_ds(&self) -> u16 {
        self.ds
    }
    #[inline]
    pub fn get_es(&self) -> u16 {
        self.es
    }
    #[inline]
    pub fn get_fs(&self) -> u16 {
        self.fs
    }
    #[inline]
    pub fn get_gs(&self) -> u16 {
        self.gs
    }
    #[inline]
    pub fn get_ss(&self) -> u16 {
        self.ss
    }

    #[inline]
    pub fn set_cs(&mut self, val: u16) {
        self.cs = val;
    }
    #[inline]
    pub fn set_ds(&mut self, val: u16) {
        self.ds = val;
    }
    #[inline]
    pub fn set_es(&mut self, val: u16) {
        self.es = val;
    }
    #[inline]
    pub fn set_fs(&mut self, val: u16) {
        self.fs = val;
    }
    #[inline]
    pub fn set_gs(&mut self, val: u16) {
        self.gs = val;
    }
    #[inline]
    pub fn set_ss(&mut self, val: u16) {
        self.ss = val;
    }

    #[inline]
    pub fn get_al(&self) -> u8 {
        self.eax as u8
    }
    #[inline]
    pub fn get_cl(&self) -> u8 {
        self.ecx as u8
    }
    #[inline]
    pub fn get_dl(&self) -> u8 {
        self.edx as u8
    }
    #[inline]
    pub fn get_bl(&self) -> u8 {
        self.ebx as u8
    }

    #[inline]
    pub fn set_al(&mut self, val: u8) {
        self.eax = (self.eax & 0xFFFF_FF00) | (val as u32)
    }
    #[inline]
    pub fn set_cl(&mut self, val: u8) {
        self.ecx = (self.ecx & 0xFFFF_FF00) | (val as u32)
    }
    #[inline]
    pub fn set_dl(&mut self, val: u8) {
        self.edx = (self.edx & 0xFFFF_FF00) | (val as u32)
    }
    #[inline]
    pub fn set_bl(&mut self, val: u8) {
        self.ebx = (self.ebx & 0xFFFF_FF00) | (val as u32)
    }

    #[inline]
    pub fn get_ah(&self) -> u8 {
        (self.eax >> 8) as u8
    }
    #[inline]
    pub fn get_ch(&self) -> u8 {
        (self.ecx >> 8) as u8
    }
    #[inline]
    pub fn get_dh(&self) -> u8 {
        (self.edx >> 8) as u8
    }
    #[inline]
    pub fn get_bh(&self) -> u8 {
        (self.ebx >> 8) as u8
    }

    #[inline]
    pub fn set_ah(&mut self, val: u8) {
        self.eax = (self.eax & 0xFFFF_00FF) | ((val as u32) << 8)
    }
    #[inline]
    pub fn set_ch(&mut self, val: u8) {
        self.ecx = (self.ecx & 0xFFFF_00FF) | ((val as u32) << 8)
    }
    #[inline]
    pub fn set_dh(&mut self, val: u8) {
        self.edx = (self.edx & 0xFFFF_00FF) | ((val as u32) << 8)
    }
    #[inline]
    pub fn set_bh(&mut self, val: u8) {
        self.ebx = (self.ebx & 0xFFFF_00FF) | ((val as u32) << 8)
    }

    #[inline]
    pub fn get_edx_eax(&self) -> u64 {
        ((self.edx as u64) << 32) | self.eax as u64
    }

    #[inline]
    pub fn set_edx_eax(&mut self, val: u64) {
        self.edx = (val >> 32) as u32;
        self.eax = val as u32;
    }

    /// The 32-bit DX:AX pair used by 16-bit multiply/divide: only the low
    /// words participate, so garbage in the high halves of EAX/EDX (routine
    /// in 32-bit code) must not leak into the dividend.
    #[inline]
    pub fn get_dx_ax(&self) -> u32 {
        ((self.edx & 0xffff) << 16) | (self.eax & 0xffff)
    }

    #[inline]
    pub fn set_dx_ax(&mut self, val: u32) {
        self.set_dx((val >> 16) as u16);
        self.set_ax(val as u16);
    }

    pub fn dump(&self) {
        println!(
            "eax={:08x} ecx={:08x} edx={:08x} ebx={:08x}\nesi={:08x} edi={:08x} esp={:08x} ebp={:08x}",
            self.eax, self.ecx, self.edx, self.ebx, self.esi, self.edi, self.esp, self.ebp
        );
    }

    pub fn dump_segments(&self) {
        println!(
            "cs={:04x} ds={:04x} es={:04x} fs={:04x} gs={:04x} ss={:04x}",
            self.cs, self.ds, self.es, self.fs, self.gs, self.ss
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dx_ax_ignores_the_high_words_of_edx_and_eax() {
        // 16-bit div/idiv read DX:AX; 32-bit code routinely leaves data in
        // the high halves of EAX/EDX, which must not enter the dividend.
        let mut regs = Regs::default();
        regs.eax = 0xdead_5678;
        regs.edx = 0xbeef_1234;
        assert_eq!(regs.get_dx_ax(), 0x1234_5678);

        regs.set_dx_ax(0xabcd_9abc);
        assert_eq!(regs.get_dx(), 0xabcd);
        assert_eq!(regs.get_ax(), 0x9abc);
        // set_dx_ax leaves the high halves alone.
        assert_eq!(regs.eax, 0xdead_9abc);
        assert_eq!(regs.edx, 0xbeef_abcd);
    }
}
