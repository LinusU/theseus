use widestring::U16String;

/// Memory represents the inner machine's memory, as a flat byte array (no paging etc.).
///
/// It is unsafely mutably shared across multiple threads.  In principle any mangling
/// that multi-threaded access can do could just as well be done by single-threaded code,
/// since it is fully under the control of the target executable.
pub struct Memory<'a> {
    pub bytes: &'a mut [u8],
    /// When true, panic on access to low memory.
    /// TODO: full memory mapping access controls etc.
    pub null_page: bool,
    /// When nonzero, `write` logs each write whose range covers this guest
    /// address together with the source call site. Set from the
    /// `THESEUS_WATCH_MEM` environment variable (hex or decimal).
    pub watch: u32,
    /// When nonzero, `write` logs each write whose value equals this u32
    /// together with the source call site and destination address — for
    /// chasing which site links a given pointer into a guest structure.
    /// Set from `THESEUS_WATCH_MEMVAL` (hex or decimal).
    pub watch_val: u32,
    /// Defensive sink for out-of-bounds `[]` indexing so guests do not
    /// panic the host.
    dummy: [u8; 1],
}

/// A trait for types that can be read from memory with .read().
pub trait MemRead: zerocopy::FromBytes {}
impl<T: zerocopy::FromBytes> MemRead for T {}

/// A trait for types that can be written to memory with .write().
pub trait MemWrite: zerocopy::IntoBytes + zerocopy::Immutable {}
impl<T: zerocopy::IntoBytes + zerocopy::Immutable> MemWrite for T {}

fn watch_addr_from_env() -> u32 {
    let Ok(var) = std::env::var("THESEUS_WATCH_MEM") else {
        return 0;
    };
    let var = var.trim();
    match var.strip_prefix("0x").or_else(|| var.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).unwrap_or(0),
        None => var.parse::<u32>().unwrap_or(0),
    }
}

/// THESEUS_WATCH_MEMVAL selects a written *value* to log (for chasing which
/// site links a given pointer into a guest structure, when
/// THESEUS_WATCH_MEM only covers the destination address).
fn watch_val_from_env() -> u32 {
    let Ok(var) = std::env::var("THESEUS_WATCH_MEMVAL") else {
        return 0;
    };
    let var = var.trim();
    match var.strip_prefix("0x").or_else(|| var.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).unwrap_or(0),
        None => var.parse::<u32>().unwrap_or(0),
    }
}

impl<'a> Memory<'a> {
    pub fn new(bytes: &'static mut [u8]) -> Self {
        Memory {
            bytes,
            null_page: true,
            watch: watch_addr_from_env(),
            watch_val: watch_val_from_env(),
            dummy: [0],
        }
    }

    pub fn unsafe_clone(&mut self) -> Memory<'a> {
        Memory {
            bytes: unsafe {
                std::slice::from_raw_parts_mut(self.bytes.as_mut_ptr(), self.bytes.len())
            },
            null_page: self.null_page,
            watch: self.watch,
            watch_val: self.watch_val,
            dummy: [0],
        }
    }

    /// A view over an arbitrary byte buffer — used by paths that read a
    /// call-time snapshot instead of live guest memory (e.g. deferred
    /// raster expansion on a producer thread).
    pub fn from_bytes_slice(bytes: &'a mut [u8]) -> Self {
        Memory {
            bytes,
            null_page: false,
            watch: 0,
            watch_val: 0,
            dummy: [0],
        }
    }

    /// Cold null-page diagnostic. Deliberately takes only the address —
    /// an opaque call receiving `&self` would let LLVM conclude the
    /// callee can write the `bytes`/`len` fields, forcing reloads on the
    /// hot path after every generated memory access.
    #[cold]
    #[track_caller]
    #[inline(never)]
    pub fn null_ptr(addr: u32) {
        log::error!(
            "null page read/write at {addr:#x} (caller {})",
            std::panic::Location::caller()
        );
    }

    /// Cold out-of-bounds read path: log and return a zeroed value. Kept
    /// out of line so `read`'s fast path is just the bounds check and
    /// load. Takes no `&self` for the same reason as `null_ptr`.
    #[cold]
    #[inline(never)]
    #[track_caller]
    fn read_oob<T: MemRead>(addr: u32) -> T {
        log::error!(
            "out-of-bounds {}-byte read at {addr:#x} (caller {})",
            std::mem::size_of::<T>(),
            std::panic::Location::caller()
        );
        let zeros = vec![0u8; std::mem::size_of::<T>()];
        T::read_from_bytes(&zeros).unwrap()
    }

    /// Cold out-of-bounds write path: log and drop the value. Takes no
    /// `&mut self` for the same reason as `null_ptr`.
    #[cold]
    #[inline(never)]
    #[track_caller]
    fn write_oob<T: MemWrite>(addr: u32) {
        log::error!(
            "out-of-bounds {}-byte write at {addr:#x} (caller {})",
            std::mem::size_of::<T>(),
            std::panic::Location::caller()
        );
    }

    #[track_caller]
    #[inline]
    fn check_access(&self, addr: u32) {
        if addr < 0x1000 && self.null_page {
            Self::null_ptr(addr);
        }
    }

    #[track_caller]
    #[inline]
    pub fn try_read<T: MemRead>(&self, addr: u32) -> Option<T> {
        self.check_access(addr);
        let start = addr as usize;
        let end = start.checked_add(std::mem::size_of::<T>())?;
        let bytes = self.bytes.get(start..end)?;
        T::read_from_bytes(bytes).ok()
    }

    #[track_caller]
    #[inline]
    pub fn read<T: MemRead>(&self, addr: u32) -> T {
        match self.try_read(addr) {
            Some(val) => val,
            None => Self::read_oob(addr),
        }
    }

    #[track_caller]
    #[inline]
    pub fn try_write<T: MemWrite>(&mut self, addr: u32, val: T) -> bool {
        self.check_access(addr);
        let start = addr as usize;
        let size = std::mem::size_of::<T>();
        let Some(end) = start.checked_add(size) else {
            return false;
        };
        let Some(bytes) = self.bytes.get_mut(start..end) else {
            return false;
        };
        let ok = val.write_to(bytes).is_ok();
        if ok && self.watch != 0 && start <= self.watch as usize && (self.watch as usize) < end {
            self.watch_log(start, end);
        }
        if ok && self.watch_val != 0 && size == 4 {
            self.watch_val_log(start, end);
        }
        ok
    }

    /// Cold `THESEUS_WATCH_VAL` hit path, kept out of line so `try_write`
    /// stays small enough to inline at every generated store site.
    #[cold]
    #[inline(never)]
    #[track_caller]
    fn watch_val_log(&self, start: usize, end: usize) {
        if u32::from_le_bytes(self.bytes[start..end].try_into().unwrap()) == self.watch_val {
            log::warn!(
                "watchval {:#x} written to {:#x} (caller {})",
                self.watch_val,
                start,
                std::panic::Location::caller()
            );
        }
    }

    /// Cold `THESEUS_WATCH_MEM` hit path.
    #[cold]
    #[inline(never)]
    #[track_caller]
    fn watch_log(&self, start: usize, end: usize) {
        log::warn!(
            "watch {:#x}: {}-byte write of {:02x?} (caller {})",
            self.watch,
            end - start,
            &self.bytes[start..end],
            std::panic::Location::caller()
        );
    }

    /// Cold out-of-bounds `[]` read path: log and return the dummy sink.
    #[cold]
    #[inline(never)]
    #[track_caller]
    fn index_oob(&self, addr: u32) -> &u8 {
        log::error!(
            "out-of-bounds byte read at {addr:#x} (caller {})",
            std::panic::Location::caller()
        );
        &self.dummy[0]
    }

    /// Cold out-of-bounds `[]` write path: log and return the dummy sink.
    #[cold]
    #[inline(never)]
    #[track_caller]
    fn index_mut_oob(&mut self, addr: u32) -> &mut u8 {
        log::error!(
            "out-of-bounds byte write at {addr:#x} (caller {})",
            std::panic::Location::caller()
        );
        &mut self.dummy[0]
    }

    #[track_caller]
    #[inline]
    pub fn write<T: MemWrite>(&mut self, addr: u32, val: T) {
        if !self.try_write(addr, val) {
            Self::write_oob::<T>(addr);
        }
    }

    #[track_caller]
    pub fn write_bytes(&mut self, addr: u32, data: &[u8]) {
        self.check_access(addr);
        let start = addr as usize;
        let Some(end) = start.checked_add(data.len()) else {
            log::error!(
                "out-of-bounds {}-byte write at {addr:#x} (caller {})",
                data.len(),
                std::panic::Location::caller()
            );
            return;
        };
        let Some(buf) = self.bytes.get_mut(start..end) else {
            log::error!(
                "out-of-bounds {}-byte write at {addr:#x} (caller {})",
                data.len(),
                std::panic::Location::caller()
            );
            return;
        };
        buf.copy_from_slice(data);
    }

    #[track_caller]
    pub fn read_str(&self, addr: u32) -> &str {
        self.check_access(addr);
        let Some(buf) = self.bytes.get(addr as usize..) else {
            log::error!(
                "out-of-bounds string read at {addr:#x} (caller {})",
                std::panic::Location::caller()
            );
            return "";
        };
        let Some(nul) = buf.iter().position(|&c| c == 0) else {
            // A string that runs to the end of memory is malformed guest data;
            // failing the read beats panicking the host.
            log::error!(
                "unterminated string at {addr:#x} (caller {})",
                std::panic::Location::caller()
            );
            return "";
        };
        let buf = &buf[..nul];
        match std::str::from_utf8(buf) {
            Ok(str) => str,
            // ANSI (CP-1252) strings may contain bytes that are not valid
            // UTF-8; treat the read as a failure rather than panicking.
            Err(err) => {
                log::error!(
                    "non-UTF-8 string at {addr:#x} (invalid byte at +{:#x}, caller {})",
                    err.valid_up_to(),
                    std::panic::Location::caller()
                );
                ""
            }
        }
    }

    /// This returns an allocated string rather than a reference due to alignment.
    #[track_caller]
    pub fn read_wstr(&self, addr: u32) -> U16String {
        self.check_access(addr);
        let Some(buf) = self.bytes.get(addr as usize..) else {
            log::error!(
                "out-of-bounds wide string read at {addr:#x} (caller {})",
                std::panic::Location::caller()
            );
            return U16String::new();
        };
        let mut str: Vec<u16> = vec![];
        for chunk in buf.chunks_exact(2) {
            if chunk == [0, 0] {
                break;
            }
            str.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        U16String::from_vec(str)
    }

    pub fn as_ptr(&self) -> *const u8 {
        self.bytes.as_ptr()
    }
}

/// A snapshot of `Memory`'s access-relevant fields as plain values.
/// Generated blocks hoist one per function (`let __mem =
/// GuestMem::of(&ctx.memory)`): SSA locals can't be aliased by guest
/// stores, so LLVM keeps `base`/`len` in registers for the whole block
/// instead of reloading `ctx.memory`'s fields after every write it
/// can't prove disjoint.
#[derive(Clone, Copy)]
pub struct GuestMem {
    base: *mut u8,
    len: usize,
    null_page: bool,
    watch: u32,
    watch_val: u32,
}

impl GuestMem {
    #[inline]
    pub fn of(mem: &Memory) -> Self {
        GuestMem {
            base: mem.bytes.as_ptr() as *mut u8,
            len: mem.bytes.len(),
            null_page: mem.null_page,
            watch: mem.watch,
            watch_val: mem.watch_val,
        }
    }

    /// Cold THESEUS_WATCH_MEM hit path — rebuilt as a slice only when a
    /// watchpoint actually fires. Takes the fields by value rather than
    /// `&self`: passing `&GuestMem` would escape the generated block's
    /// `__mem` alloca into a call, which blocks LLVM from marking that
    /// function's tail-position block dispatch as a `tail` call.
    #[cold]
    #[inline(never)]
    #[track_caller]
    fn watch_log(base: *mut u8, len: usize, watch: u32, start: usize, end: usize) {
        let bytes = unsafe { std::slice::from_raw_parts(base, len) };
        log::warn!(
            "watch {:#x}: {}-byte write of {:02x?} (caller {})",
            watch,
            end - start,
            &bytes[start..end],
            std::panic::Location::caller()
        );
    }

    /// Cold THESEUS_WATCH_MEMVAL hit path — by-value fields for the same
    /// tail-call reason as `watch_log`.
    #[cold]
    #[inline(never)]
    #[track_caller]
    fn watch_val_log(base: *mut u8, len: usize, watch_val: u32, start: usize, end: usize) {
        let bytes = unsafe { std::slice::from_raw_parts(base, len) };
        if u32::from_le_bytes(bytes[start..end].try_into().unwrap()) == watch_val {
            log::warn!(
                "watchval {:#x} written to {:#x} (caller {})",
                watch_val,
                start,
                std::panic::Location::caller()
            );
        }
    }

    #[track_caller]
    #[inline]
    pub fn read<T: MemRead>(&self, addr: u32) -> T {
        if addr < 0x1000 && self.null_page {
            Memory::null_ptr(addr);
        }
        let start = addr as usize;
        // `addr` is a widened u32 so start+size can't overflow a usize.
        let end = start + std::mem::size_of::<T>();
        if end <= self.len {
            // Every type in MemRead accepts all bit patterns, so an
            // unaligned read is a valid T on the little-endian host.
            unsafe { std::ptr::read_unaligned(self.base.add(start) as *const T) }
        } else {
            Memory::read_oob(addr)
        }
    }

    #[track_caller]
    #[inline]
    pub fn write<T: MemWrite>(&self, addr: u32, val: T) {
        if addr < 0x1000 && self.null_page {
            Memory::null_ptr(addr);
        }
        let start = addr as usize;
        let size = std::mem::size_of::<T>();
        let end = start + size;
        if end > self.len {
            Memory::write_oob::<T>(addr);
            return;
        }
        unsafe { std::ptr::write_unaligned(self.base.add(start) as *mut T, val) };
        if self.watch != 0 && start <= self.watch as usize && (self.watch as usize) < end {
            Self::watch_log(self.base, self.len, self.watch, start, end);
        }
        if self.watch_val != 0 && size == 4 {
            Self::watch_val_log(self.base, self.len, self.watch_val, start, end);
        }
    }
}

impl Memory<'static> {
    pub fn leak_new(size: usize) -> Self {
        // safety: safe to assume_init on zeroed u8
        let memory: Box<[u8]> = unsafe { Box::<[u8]>::new_zeroed_slice(size).assume_init() };
        let static_memory: &'static mut [u8] = Box::leak(memory);
        Memory::new(static_memory)
    }
}

impl<'a> std::ops::Index<u32> for Memory<'a> {
    type Output = u8;

    #[track_caller]
    #[inline]
    fn index(&self, addr: u32) -> &Self::Output {
        self.check_access(addr);
        let start = addr as usize;
        match self.bytes.get(start) {
            Some(byte) => byte,
            None => self.index_oob(addr),
        }
    }
}

impl<'a> std::ops::IndexMut<u32> for Memory<'a> {
    #[track_caller]
    #[inline]
    fn index_mut(&mut self, addr: u32) -> &mut Self::Output {
        self.check_access(addr);
        let start = addr as usize;
        if self.bytes.get(start).is_none() {
            return self.index_mut_oob(addr);
        }
        &mut self.bytes[start]
    }
}

impl<'a> std::ops::Index<std::ops::RangeFrom<u32>> for Memory<'a> {
    type Output = [u8];

    #[track_caller]
    fn index(&self, index: std::ops::RangeFrom<u32>) -> &Self::Output {
        self.check_access(index.start);
        self.bytes
            .get(index.start as usize..)
            .unwrap_or(&self.dummy[..0])
    }
}

impl<'a> std::ops::IndexMut<std::ops::RangeFrom<u32>> for Memory<'a> {
    #[track_caller]
    fn index_mut(&mut self, index: std::ops::RangeFrom<u32>) -> &mut Self::Output {
        self.check_access(index.start);
        if let Some(slice) = self.bytes.get_mut(index.start as usize..) {
            slice
        } else {
            &mut self.dummy[..0]
        }
    }
}

impl<'a> std::ops::Index<std::ops::Range<u32>> for Memory<'a> {
    type Output = [u8];

    #[track_caller]
    fn index(&self, index: std::ops::Range<u32>) -> &Self::Output {
        self.check_access(index.start);
        self.bytes
            .get(index.start as usize..index.end as usize)
            .unwrap_or(&self.dummy[..0])
    }
}

impl<'a> std::ops::IndexMut<std::ops::Range<u32>> for Memory<'a> {
    #[track_caller]
    fn index_mut(&mut self, index: std::ops::Range<u32>) -> &mut Self::Output {
        self.check_access(index.start);
        if let Some(slice) = self.bytes.get_mut(index.start as usize..index.end as usize) {
            slice
        } else {
            &mut self.dummy[..0]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_str_returns_guest_string() {
        let memory = Memory::leak_new(0x2000);
        memory.bytes[0x1000..0x1006].copy_from_slice(b"hello\0");
        assert_eq!(memory.read_str(0x1000), "hello");
    }

    #[test]
    fn read_str_does_not_panic_on_unterminated_string() {
        let memory = Memory::leak_new(0x2000);
        memory.bytes[0x1fff] = b'x';
        // No NUL between 0x1fff and the end of memory.
        assert_eq!(memory.read_str(0x1fff), "");
    }

    #[test]
    fn read_str_does_not_panic_on_non_utf8_string() {
        let memory = Memory::leak_new(0x2000);
        memory.bytes[0x1000..0x1005].copy_from_slice(b"caf\xe9\0");
        assert_eq!(memory.read_str(0x1000), "");
    }

    #[test]
    fn index_does_not_panic_on_out_of_bounds() {
        let mut memory = Memory::leak_new(0x100);

        // Single-byte out-of-bounds reads return 0 and writes hit the dummy sink.
        assert_eq!(memory[0x1000], 0);
        memory[0x1000] = 0xab;
        assert_eq!(memory[0x1000], 0xab);

        // Range and RangeFrom out-of-bounds produce empty slices.
        assert_eq!(memory[0x1000..0x1001].len(), 0);
        assert_eq!(memory[0x1000..].len(), 0);
        memory[0x1000..0x1001].fill(0xcd);
        memory[0x1000..].fill(0xcd);

        // In-bound access still works and is not touched by the out-of-bounds writes.
        memory[0x10] = 0x42;
        assert_eq!(memory[0x10], 0x42);
        memory[0x10..0x12].copy_from_slice(&[0x12, 0x34]);
        assert_eq!(&memory[0x10..0x12], &[0x12, 0x34]);
    }
}
