//! Coverage statistics of the gathered blocks relative to the parts of memory that
//! we think contain executable code (or jump table data).

use super::Traverse;
use crate::BlockType;

impl<'a> Traverse<'a> {
    /// Merged, sorted spans of all discovered blocks plus known data ranges.
    fn covered_ranges(&self) -> Vec<std::ops::Range<u32>> {
        let mut spans: Vec<std::ops::Range<u32>> = Vec::new();
        for block in self.blocks.values() {
            if let BlockType::Instrs(instrs) = &block.ty {
                spans.push(
                    instrs.first().unwrap().ip.to_addr()
                        ..instrs.last().unwrap().next_ip().to_addr(),
                );
            }
        }
        spans.extend(self.data_ranges.iter().cloned());
        spans.sort_by_key(|r| r.start);
        let mut merged: Vec<std::ops::Range<u32>> = Vec::new();
        for span in spans {
            match merged.last_mut() {
                Some(last) if span.start <= last.end => last.end = last.end.max(span.end),
                _ => merged.push(span),
            }
        }
        merged
    }

    /// Uncovered ranges within the code section.
    pub fn gaps(&self) -> Vec<std::ops::Range<u32>> {
        let covered = self.covered_ranges();
        let mut gaps = Vec::new();
        for code in self.module.code_memory() {
            let mut pos = code.start;
            for range in covered.iter().skip_while(|range| range.end <= code.start) {
                if range.start >= code.end {
                    break;
                }
                if range.start > pos {
                    gaps.push(pos..range.start);
                }
                pos = pos.max(range.end);
            }
            if pos < code.end {
                gaps.push(pos..code.end);
            }
        }
        gaps
    }

    pub fn report_coverage(&self) {
        let total: u32 = self
            .module
            .code_memory()
            .iter()
            .map(|range| range.end - range.start)
            .sum();
        if total == 0 {
            return;
        }
        let mut gaps = self.gaps();
        let uncovered: u32 = gaps.iter().map(|range| range.end - range.start).sum();
        let covered = total - uncovered;
        let blocks = self
            .blocks
            .values()
            .filter(|b| matches!(b.ty, BlockType::Instrs(_)))
            .count();
        log::info!(
            "code coverage: {covered:#x}/{total:#x} bytes ({:.1}%), {blocks} blocks",
            covered as f64 / total as f64 * 100.0
        );
        gaps.sort_by_key(|r| std::cmp::Reverse(r.end - r.start));
        for gap in gaps.iter().take(5) {
            log::info!(
                "  uncovered: {:08x}..{:08x} ({:#x} bytes)",
                gap.start,
                gap.end,
                gap.end - gap.start
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Gather, Module, State, WindowsModule};

    #[test]
    fn gaps_exclude_space_between_executable_sections() {
        let mut state = State {
            module: Module::Windows(WindowsModule {
                code_memory: vec![0x1000..0x2000, 0x4000..0x5000],
                ..Default::default()
            }),
            ..Default::default()
        };
        let gather = Gather {
            scan_immediates: false,
            scan_memory: false,
            scan_prologues: false,
            entry_points: Vec::new(),
        };
        let mut traverse = Traverse::new(&mut state, &gather);
        traverse.data_ranges.push(0x1800..0x4200);
        assert_eq!(traverse.gaps(), vec![0x1000..0x1800, 0x4200..0x5000]);
    }
}
