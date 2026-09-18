use crate::{Cont, ContFn, Flags, Memory, Regs, SegOfs, fpu::FPU, mmx::MMX, segofs, xmm::XMM};

pub struct CPU {
    pub regs: Regs,
    pub flags: Flags,
    pub fpu: FPU,
    pub mmx: MMX,
    pub xmm: XMM,
    pub real_mode: bool,
    /// SSE MXCSR register, kept for stmxcsr/ldmxcsr state even though no SSE
    /// unit is modeled.
    pub mxcsr: u32,
    /// Dispatch-chain budget, not CPU state: generated code tail-calls the
    /// next block directly for statically-known edges, and every 256th
    /// chained edge bounces through the trampoline instead. That bounds
    /// native-stack depth if a backend ever fails to sibling-call the tail
    /// call, at the cost of one wraparound check per edge.
    pub hops: u8,
}

impl Default for CPU {
    fn default() -> Self {
        Self {
            regs: Regs::default(),
            flags: Flags::default(),
            fpu: FPU::default(),
            mmx: MMX::default(),
            xmm: XMM::default(),
            real_mode: false,
            mxcsr: 0x1f80,
            hops: 0,
        }
    }
}

impl CPU {
    pub fn dump(&self) {
        self.regs.dump();
        if self.real_mode {
            self.regs.dump_segments();
        }
        // self.flags.dump();
        // self.fpu.dump();
        // self.mmx.dump();
    }
}

/// Cache of recently taken indirect jumps.
///
/// A program calls through function pointers and COM vtables constantly, but
/// lands on few distinct targets: one game measured 935 of them across 24k
/// blocks, where these 64 entries answered 99.7% of lookups. That leaves the
/// search below cold enough that its cost stops mattering.
pub struct BlockCache {
    /// Direct-mapped on the low bits of the address. A slot stores the address
    /// it holds so a collision is caught on lookup. Per-slot cells because
    /// `indirect` only has `&self`.
    slots: [std::cell::Cell<Option<(u32, ContFn)>>; BlockCache::SIZE],
}

impl BlockCache {
    // 64 slots thrash on MM2's vtable-heavy call sites (indirect_slow was
    // ~1.3% of a race-phase profile); ~935 distinct targets make 1024
    // ~91% full — conflict misses dominate. 2048 halves the load factor
    // while keeping the probe to a few instructions.
    const SIZE: usize = 2048;

    #[inline]
    fn slot(addr: u32) -> usize {
        // Code addresses are >=4-aligned, so `addr & (SIZE-1)` would
        // leave the low two bits of every bucket index always zero —
        // only a quarter of the table would ever be used. Shift the
        // dead bits off first so all SIZE slots can hit.
        (addr as usize >> 2) & (Self::SIZE - 1)
    }

    #[inline]
    fn get(&self, addr: u32) -> Option<ContFn> {
        match self.slots[Self::slot(addr)].get() {
            Some((cached, func)) if cached == addr => Some(func),
            _ => None,
        }
    }

    #[inline]
    fn insert(&self, addr: u32, func: ContFn) {
        self.slots[Self::slot(addr)].set(Some((addr, func)));
    }
}

impl Default for BlockCache {
    fn default() -> Self {
        BlockCache {
            slots: std::array::from_fn(|_| Default::default()),
        }
    }
}

pub struct Context {
    pub cpu: CPU,
    pub thread_handle: u32,
    pub thread_id: u32,
    // TODO: we currently use a single leaked static memory to allow it to be shared between threads.
    pub memory: Memory<'static>,
    pub blocks: &'static [(u32, ContFn)],
    pub cache: BlockCache,
}

impl Context {
    /// Given an address (jump target), look up the Cont registered for it.
    #[inline]
    pub fn indirect16(&self, addr: SegOfs) -> Cont {
        self.indirect(addr.abs())
    }

    /// Given an address (jump target), look up the Cont registered for it.
    #[inline]
    pub fn indirect32(&self, addr: u32) -> Cont {
        self.indirect(addr)
    }

    /// Given an address (jump target), look up the Cont registered for it.
    /// The hot path is a direct-mapped cache probe; misses and the null check
    /// bounce to a cold out-of-line path.
    #[inline]
    pub fn indirect(&self, addr: u32) -> Cont {
        if addr != 0
            && let Some(func) = self.cache.get(addr)
        {
            return Cont(func);
        }
        self.indirect_slow(addr)
    }

    /// Cache-miss / null / unknown-target path for `indirect`.
    #[cold]
    #[inline(never)]
    fn indirect_slow(&self, addr: u32) -> Cont {
        if addr == 0 {
            self.dump();
            log::error!("jmp to null ptr");
            return Cont(crate::halt);
        }
        // TODO: this would be faster as a perfect hash if we really cared.
        let Ok(index) = self.blocks.binary_search_by_key(&addr, |(addr, _)| *addr) else {
            self.dump();
            crate::log_missing_addr(addr);
            log::error!(
                "jmp to unknown addr {addr:#010x}; \
                 re-run tc with --entry-points-file (see THESEUS_MISSING_ADDRS)"
            );
            return Cont(crate::halt);
        };
        let func = self.blocks[index].1;
        self.cache.insert(addr, func);
        Cont(func)
    }
}

impl Context {
    pub fn dump_stack32(&self) {
        let esp = self.cpu.regs.esp;
        println!("stack:");
        for i in 0..24 {
            let Some(addr) = esp.checked_add(i * 4) else {
                break;
            };
            if addr
                .checked_add(4)
                .is_none_or(|end| end > self.memory.bytes.len() as u32)
            {
                break;
            }
            println!("{addr:08x} {:08x}", self.memory.read::<u32>(addr));
        }
    }

    pub fn dump_memory16(&self, seg: u16, ofs: u16, count: u16) {
        for i in 0..count {
            let Ok(ofs) = u16::try_from(u32::from(ofs) + u32::from(i) * 2) else {
                break;
            };
            let addr = segofs(seg, ofs);
            if addr + 2 > self.memory.bytes.len() as u32 {
                break;
            }
            println!("{seg:04x}:{ofs:04x} {:04x}", self.memory.read::<u16>(addr));
        }
    }

    pub fn dump_stack16(&self) {
        let seg = self.cpu.regs.get_ss();
        let sp = self.cpu.regs.get_sp();
        println!("stack:");
        self.dump_memory16(seg, sp, 8);
    }

    /// Dump the 32-bit words at `addr` when it points into mapped memory.
    /// Indirect-call failures usually implicate an object held in a `this`
    /// register, whose first word is often a vtable identifying the type.
    /// The window reaches deep enough to cover the list nodes this game
    /// keeps handler tables and pending-call slots inside (to +0xd0).
    fn dump_pointed32(&self, name: &str, addr: u32) {
        if addr < 0x1000
            || addr
                .checked_add(52 * 4)
                .is_none_or(|end| end > self.memory.bytes.len() as u32)
        {
            return;
        }
        let words: Vec<u32> = (0..52)
            .map(|i| self.memory.read::<u32>(addr + i * 4))
            .collect();
        for (row, chunk) in words.chunks(4).enumerate() {
            let at = addr + row as u32 * 16;
            println!("{name}={addr:08x} +{at:08x}: {chunk:08x?}");
        }
    }

    pub fn dump(&self) {
        self.cpu.dump();
        println!("thread_id={}", self.thread_id);
        if self.cpu.real_mode {
            self.dump_stack16();
            return;
        }
        self.dump_pointed32("ecx", self.cpu.regs.ecx);
        self.dump_pointed32("esi", self.cpu.regs.esi);
        self.dump_pointed32("edi", self.cpu.regs.edi);
        self.dump_stack32();
        // Walk the ebp chain for a mini backtrace: each frame's [ebp+4]
        // is the caller's return address — the code site that made the
        // call, which names the dispatch path better than the registers.
        let mut ebp = self.cpu.regs.ebp;
        print!("frames:");
        for _ in 0..10 {
            if ebp < 0x1000
                || ebp
                    .checked_add(8)
                    .is_none_or(|end| end > self.memory.bytes.len() as u32)
            {
                break;
            }
            let caller_ebp = self.memory.read::<u32>(ebp);
            let ret = self.memory.read::<u32>(ebp + 4);
            print!(" {ret:08x}");
            if caller_ebp <= ebp {
                break;
            }
            ebp = caller_ebp;
        }
        println!();
        // Heap-looking stack words are often the object behind the crash —
        // a caller's frame local holding the node a list walk picked. The
        // scan reaches a few frames up beyond the printed stack window.
        let regs = [self.cpu.regs.ecx, self.cpu.regs.esi, self.cpu.regs.edi];
        let mut seen = Vec::new();
        for i in 0..32 {
            let Some(addr) = self.cpu.regs.esp.checked_add(i * 4) else {
                break;
            };
            if addr + 4 > self.memory.bytes.len() as u32 {
                break;
            }
            let value = self.memory.read::<u32>(addr);
            if !(0x800000..self.memory.bytes.len() as u32 - 16).contains(&value)
                || regs.contains(&value)
                || seen.contains(&value)
            {
                continue;
            }
            seen.push(value);
            if seen.len() > 6 {
                break;
            }
            self.dump_pointed32(&format!("stack[{addr:08x}]"), value);
        }
    }

    /// Per-instruction trace hook emitted by `tc --trace` for flat (Windows)
    /// modules: prints the instruction pointer followed by the register file.
    pub fn dump_trace(&self, ip: u32) {
        println!("eip={ip:08x}");
        self.cpu.regs.dump();
    }

    pub fn dump_dosbox(&self, ip: u16) {
        // 0813:0000FF30  xchg si,ax
        // EAX:0000000C EBX:00000001 ECX:00000005 EDX:00000D0B
        // ESI:0000F060 EDI:0000011F EBP:00000100 ESP:0000FFF4
        // DS:0813 ES:0813 FS:0000 GS:0000 SS:0813 CF:1 ZF:0 SF:0 OF:0 IF:1
        println!("{cs:04X}:{ip:08X}", cs = self.cpu.regs.cs);
        println!(
            "EAX:{:08X} EBX:{:08X} ECX:{:08X} EDX:{:08X}",
            self.cpu.regs.eax, self.cpu.regs.ebx, self.cpu.regs.ecx, self.cpu.regs.edx
        );
        println!(
            "ESI:{:08X} EDI:{:08X} EBP:{:08X} ESP:{:08X}",
            self.cpu.regs.esi, self.cpu.regs.edi, self.cpu.regs.ebp, self.cpu.regs.esp
        );
        println!(
            "DS:{:04X} ES:{:04X} FS:{:04X} GS:{:04X} SS:{:04X}",
            self.cpu.regs.ds,
            self.cpu.regs.es,
            self.cpu.regs.fs,
            self.cpu.regs.gs,
            self.cpu.regs.ss
        );
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn dump_ctx(ctx: &Context) {
    ctx.dump();
}
