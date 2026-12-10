//! Instruction stream traversal, scanning for basic blocks.

mod block;
mod coverage;
mod ip;
mod jump_table;
mod report;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

pub use ip::IP;
pub use report::Report;

use crate::{AddrInfo, Block, BlockType, Import, Module, State, memory::Memory};

#[derive(Clone)]
pub enum EntryPoint {
    Single(IP),
    Range(std::ops::Range<IP>),
}

#[derive(Default)]
pub struct Gather {
    pub scan_immediates: bool,
    pub scan_memory: bool,
    pub scan_prologues: bool,

    pub entry_points: Vec<EntryPoint>,
}

impl Gather {
    pub fn run(self, state: &mut State) -> (HashMap<u32, Block>, Report) {
        let mut traverse = Traverse::new(state, &self);
        traverse.run();
        let report = traverse.generate_report();
        let blocks = traverse.blocks.into_iter().collect();
        (blocks, report)
    }
}

/// Queue of IPs that we will visit to read more basic blocks.
/// Internally tracks whether we've visited an IP before.
#[derive(Default)]
struct IPQueue {
    /// Queue of IPs we intend to gather code from.
    queue: VecDeque<IP>,

    /// Lower-confidence code addresses (from scans); validated before decoding.
    /// TODO: switch from u32 to IP, share more code.
    candidates: VecDeque<u32>,

    /// Addresses we've visited already and decided don't contain code.
    /// (Addresses that did contain code are inserted in Traverse.blocks.)
    invalid: HashSet<u32>,
}

impl IPQueue {
    pub fn enqueue(&mut self, ip: IP) {
        // log::info!("enqueue {ip}");
        // let IP::Seg(seg, ofs) = ip else { panic!() };
        // if ofs > 0x8000 {
        //     panic!();
        // }
        self.queue.push_back(ip);
    }

    pub fn pop(&mut self, blocks: &BTreeMap<u32, Block>) -> Option<IP> {
        while let Some(ip) = self.queue.pop_front() {
            let addr = ip.to_addr();
            if blocks.contains_key(&addr) || self.invalid.contains(&addr) {
                continue;
            }
            return Some(ip);
        }
        None
    }

    fn add_candidate(&mut self, addr: u32) {
        self.candidates.push_back(addr);
    }

    /// TODO: switch from u32 to IP, share more code.
    pub fn pop_candidate(&mut self, blocks: &BTreeMap<u32, Block>) -> Option<u32> {
        while let Some(addr) = self.candidates.pop_front() {
            if blocks.contains_key(&addr) || self.invalid.contains(&addr) {
                continue;
            }
            return Some(addr);
        }
        None
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty() && self.candidates.is_empty()
    }
}

/// Data managed while traversing the executable code.
struct Traverse<'a> {
    gather: &'a Gather,
    module: &'a Module,
    mem: &'a Memory,
    addr_info: &'a HashMap<u32, AddrInfo>,
    deferred_imports: &'a HashSet<String>,

    /// Address of IAT entry => function it refers to.
    iat_refs: HashMap<u32, &'a Import>,
    queue: IPQueue,
    /// Jump table addresses already scanned.
    seen_tables: HashSet<u32>,
    /// Ranges within code sections that are known to be data (e.g. jump tables).
    data_ranges: Vec<std::ops::Range<u32>>,
    blocks: BTreeMap<u32, Block>,
}

impl<'a> Traverse<'a> {
    fn new(state: &'a mut State, gather: &'a Gather) -> Traverse<'a> {
        Traverse {
            gather,
            module: &state.module,
            mem: &state.mem,
            addr_info: &state.addr_info,
            deferred_imports: &state.deferred_imports,

            iat_refs: Default::default(),
            queue: IPQueue::default(),
            seen_tables: HashSet::new(),
            data_ranges: Vec::new(),
            blocks: Default::default(),
        }
    }

    fn run(&mut self) {
        if let Module::Windows(module) = self.module {
            for import in &module.imports {
                if !import.data {
                    let name = format!("{}!{}", import.dll, import.func);
                    let block = if self.deferred_imports.contains(&name) {
                        Block {
                            name: Some(format!("deferred_import_{:x}", import.addr)),
                            ty: BlockType::DeferredImport(name),
                        }
                    } else {
                        Block {
                            name: None,
                            ty: BlockType::Stdcall(format!("{}::{}", import.dll, import.func)),
                        }
                    };
                    self.blocks.insert(import.addr, block);
                }
                self.iat_refs.insert(import.iat_addr, &import);
            }
        }

        for (&addr, info) in self.addr_info.iter() {
            if info.is_extern {
                self.blocks.insert(
                    addr,
                    Block {
                        name: Some(info.name.clone()),
                        ty: BlockType::Extern(addr),
                    },
                );
            }
        }

        self.queue.enqueue(self.module.entry_point());
        if let Module::Windows(module) = self.module {
            for &addr in &module.relocated_code_pointers {
                self.queue.add_candidate(addr);
            }
            for dll in &module.dlls {
                if let Some(addr) = dll.init {
                    self.queue.enqueue(IP::Flat(addr));
                }
                for &addr in dll.exports.values() {
                    if self.module.is_code(addr) {
                        self.queue.enqueue(IP::Flat(addr));
                    }
                }
            }
        }
        for entry_point in self.gather.entry_points.iter() {
            match entry_point {
                EntryPoint::Single(addr) => self.queue.enqueue(*addr),
                EntryPoint::Range(r) => {
                    let mut ip = r.start;
                    while ip < r.end {
                        let Ok(block) = self.decode_one(ip) else {
                            log::warn!("failed to decode range {r:#?} at {}", ip);
                            break;
                        };
                        let BlockType::Instrs(instrs) = &block.ty else {
                            unreachable!();
                        };
                        let next = instrs.last().unwrap().next_ip();
                        self.blocks.insert(ip.to_addr(), block);
                        ip = next;
                    }
                }
            }
        }
        if self.gather.scan_memory {
            self.scan_for_pointers();
        }

        self.drain();

        if self.gather.scan_prologues {
            if self.module.segment_addressed() {
                log::warn!("--scan-prologues not supported for segmented (DOS) modules");
            } else {
                loop {
                    self.scan_gaps_for_prologues();
                    if self.queue.is_empty() {
                        break;
                    }
                    log::info!("prologue scan added new candidates");
                    self.drain();
                }
            }
        }

        self.report_coverage();

        self.generate_report();
    }

    /// Process the high-confidence queue to exhaustion, interleaved with promoting
    /// scanned (lower-confidence) candidates one at a time.
    fn drain(&mut self) {
        loop {
            while let Some(ip) = self.queue.pop(&self.blocks) {
                self.process(ip);
            }

            let Some(addr) = self.queue.pop_candidate(&self.blocks) else {
                break;
            };
            if let Some(start) = self.find_containing_block(addr) {
                // A pointer can name an instruction already discovered by
                // fallthrough. Preserve that decode and make the instruction
                // an entry point without accepting pointers into its bytes.
                let BlockType::Instrs(instructions) = &mut self.blocks.get_mut(&start).unwrap().ty
                else {
                    unreachable!();
                };
                if let Some(index) = instructions
                    .iter()
                    .position(|instr| instr.ip.to_addr() == addr)
                {
                    let tail = instructions.split_off(index);
                    self.blocks.insert(
                        addr,
                        Block {
                            name: self.addr_info.get(&addr).map(|info| info.name.clone()),
                            ty: BlockType::Instrs(tail),
                        },
                    );
                }
                continue;
            }
            if !self.looks_like_code(addr) {
                continue;
            }
            self.queue.enqueue(self.module.local_addr(addr));
        }
    }

    fn process(&mut self, ip: IP) {
        let addr = ip.to_addr();

        // If this ip is contained within an existing block, it means it is a
        // jmp within some other code.
        // Re-queue the other block for re-parsing after this one so that it can be split.
        if let Some(baddr) = self.find_containing_block(addr) {
            if let Some(block) = self.blocks.remove(&baddr) {
                if let BlockType::Instrs(instrs) = &block.ty {
                    self.queue.enqueue(instrs[0].ip);
                }
            }
        }

        match self.decode_one(ip) {
            Ok(block) => {
                self.blocks.insert(addr, block);
            }
            Err(e) => {
                log::warn!("omitting {ip}: {e}");
                self.queue.invalid.insert(addr);
            }
        }
    }

    /// If addr falls in the middle of an existing block, return that block's address.
    fn find_containing_block(&self, addr: u32) -> Option<u32> {
        let (&baddr, block) = self.blocks.range(..addr).last()?;
        if let BlockType::Instrs(instrs) = &block.ty {
            let range =
                instrs.first().unwrap().ip.to_addr()..instrs.last().unwrap().next_ip().to_addr();
            if range.contains(&addr) {
                return Some(baddr);
            }
        }
        None
    }

    fn looks_like_ascii(&self, data: &[u8]) -> bool {
        for (i, c) in data.iter().copied().enumerate() {
            if c == 0 {
                return i > 8; // minimum string length
            }
            if !(c == 0xa || (0x20..0x7f).contains(&c)) {
                return false;
            }
        }
        false
    }

    /// Check if the data at the given address looks like it might be utf16 text.
    fn looks_like_utf16(&self, data: &[u8]) -> bool {
        for (i, [lo, hi]) in data.as_chunks::<2>().0.iter().copied().enumerate() {
            if hi != 0 {
                return false;
            }
            if lo == 0 {
                return i > 4; // minimum string length
            }
            if lo > 0x7f {
                return false;
            }
        }
        false
    }

    /// Cheap validation for scanned code address candidates: the bytes must
    /// decode as plausible instructions.
    fn looks_like_code(&self, addr: u32) -> bool {
        if !self.module.is_code(addr) {
            return false;
        }
        let data = self.mem.slice_all(addr);
        if data.len() < 2 || data[0] == 0 {
            return false;
        }
        let len = data.len().min(64);
        if self.looks_like_utf16(&data[..len]) {
            return false;
        }
        if self.looks_like_ascii(&data[..len]) {
            return false;
        }
        let mut decoder = iced_x86::Decoder::with_ip(
            self.module.bitness(),
            &data[..len],
            addr as u64,
            iced_x86::DecoderOptions::NONE,
        );
        let mut n = 0;
        while decoder.can_decode() {
            let instr = decoder.decode();
            if instr.is_invalid() {
                // Truncated final instruction is fine; garbage is not.
                return n > 0 && decoder.position() + 16 > len;
            }
            n += 1;
            use iced_x86::FlowControl::*;
            match instr.flow_control() {
                Return | UnconditionalBranch | IndirectBranch | Interrupt => break,
                _ => {}
            }
            if n >= 4 {
                break;
            }
        }
        n >= 1
    }

    fn decode_one(&mut self, block_ip: IP) -> anyhow::Result<Block> {
        let instrs = block::BlockDecoder::new(self, block_ip).go()?;
        let info = self.addr_info.get(&block_ip.to_addr());
        Ok(Block {
            name: info.map(|info| info.name.clone()),
            ty: BlockType::Instrs(instrs),
        })
    }

    fn scan_for_pointers(&mut self) {
        if self.module.segment_addressed() {
            log::error!("--scan-memory not supported for segmented (DOS) modules");
            return;
        }
        let code = self.module.code_memory();
        let mut found = Vec::new();
        for mapping in self.mem.mappings.vec() {
            if mapping.addr == 0 || code.iter().any(|range| mapping.addr == range.start) {
                continue;
            }
            log::info!("scanning mapping {:?}", mapping);
            let data = self.mem.slice(mapping.addr, mapping.size);
            for ofs in 0..data.len().saturating_sub(4) {
                let value =
                    u32::from_le_bytes([data[ofs], data[ofs + 1], data[ofs + 2], data[ofs + 3]]);
                if self.module.is_code(value) {
                    found.push(value);
                }
            }
        }
        for value in found {
            self.queue.add_candidate(value);
        }
    }

    /// Search uncovered code for frame-pointer and MSVC exception-frame
    /// prologues that may be reached only through an indirect call.
    fn scan_gaps_for_prologues(&mut self) {
        let code = self.module.code_memory();
        for gap in self.gaps() {
            let data = self.mem.slice(gap.start, gap.end - gap.start);
            for (offset, start) in data.windows(3).enumerate() {
                let frame_pointer = start == [0x55, 0x8b, 0xec];
                let exception_frame =
                    start == [0x64, 0xa1, 0] && seh_prologue(&data[offset..], code);
                if frame_pointer || exception_frame {
                    self.queue.add_candidate(gap.start + offset as u32);
                }
            }
        }
    }

    pub fn generate_report(&self) -> Report {
        use report::*;
        let mut report = Report::default();
        for (&addr, imp) in self.iat_refs.iter() {
            report.iat.push(IATEntry {
                addr,
                func: format!("{dll}!{func}", dll = imp.dll, func = imp.func),
            });
        }
        report
    }
}

/// mov eax, fs:[0]; push -1; push handler; push eax; mov fs:[0], esp.
fn seh_prologue(bytes: &[u8], code: &[std::ops::Range<u32>]) -> bool {
    let Some(
        [
            0x64,
            0xa1,
            0,
            0,
            0,
            0,
            0x6a,
            0xff,
            0x68,
            handler @ ..,
            0x50,
            0x64,
            0x89,
            0x25,
            0,
            0,
            0,
            0,
        ],
    ) = bytes.get(..21)
    else {
        return false;
    };
    let handler = u32::from_le_bytes(handler.try_into().unwrap());
    code.iter().any(|range| range.contains(&handler))
}
