use crate::codegen::{self, CodeGen, instr_name};

fn is_mmx_reg(reg: iced_x86::Register) -> bool {
    use iced_x86::Register::*;
    matches!(reg, MM0 | MM1 | MM2 | MM3 | MM4 | MM5 | MM6 | MM7)
}

fn mmx_reg(reg: iced_x86::Register) -> String {
    use iced_x86::Register::*;
    match reg {
        MM0 => "ctx.cpu.mmx.mm0".into(),
        MM1 => "ctx.cpu.mmx.mm1".into(),
        MM2 => "ctx.cpu.mmx.mm2".into(),
        MM3 => "ctx.cpu.mmx.mm3".into(),
        MM4 => "ctx.cpu.mmx.mm4".into(),
        MM5 => "ctx.cpu.mmx.mm5".into(),
        MM6 => "ctx.cpu.mmx.mm6".into(),
        MM7 => "ctx.cpu.mmx.mm7".into(),
        _ => unreachable!(),
    }
}

impl<'a> CodeGen<'a> {
    fn mmx_get(&self, instr: &iced_x86::Instruction, n: u32) -> String {
        use iced_x86::OpKind::*;
        match instr.op_kind(n) {
            Register => mmx_reg(instr.op_register(n)),
            Memory => codegen::get_mem("u64".into(), self.gen_addr(instr)),
            Immediate8 => format!("{:#x}u64", instr.immediate8()),
            k => todo!("{k:?}"),
        }
    }

    fn mmx_get_32(&self, instr: &iced_x86::Instruction, n: u32) -> String {
        use iced_x86::OpKind::*;
        match instr.op_kind(n) {
            Register if is_mmx_reg(instr.op_register(n)) => {
                format!("{} as u32", mmx_reg(instr.op_register(n)))
            }
            Memory => codegen::get_mem("u32".into(), self.gen_addr(instr)),
            _ => self.get_op(instr, n),
        }
    }

    fn mmx_set(&self, instr: &iced_x86::Instruction, n: u32, expr: String) -> String {
        use iced_x86::OpKind::*;
        match instr.op_kind(n) {
            Register => format!("{} = {};", mmx_reg(instr.op_register(n)), expr),
            Memory => {
                let addr = self.gen_addr(instr);
                codegen::set_mem("u64".into(), addr, expr)
            }
            _ => unreachable!(),
        }
    }

    fn mmx_set_32(&self, instr: &iced_x86::Instruction, n: u32, expr: String) -> String {
        use iced_x86::OpKind::*;
        if matches!(instr.op_kind(n), Register) {
            let reg = instr.op_register(n);
            if is_mmx_reg(reg) {
                return format!("{} = {} as u64;", mmx_reg(reg), expr);
            }
        }
        self.set_op(instr, n, expr)
    }

    pub fn codegen_mmx(&mut self, instr: &iced_x86::Instruction) -> bool {
        use iced_x86::Mnemonic::*;
        // Some packed integer mnemonics have both MMX and XMM forms.
        if instr.mnemonic() != Emms
            && !(0..instr.op_count()).any(|n| is_mmx_reg(instr.op_register(n)))
        {
            return false;
        }
        match instr.mnemonic() {
            Movd => self.line(self.mmx_set_32(instr, 0, self.mmx_get_32(instr, 1))),
            Movq => self.line(self.mmx_set(instr, 0, self.mmx_get(instr, 1))),

            Pxor => {
                self.line(self.mmx_set(
                    instr,
                    0,
                    format!("{} ^ {}", self.mmx_get(instr, 0), self.mmx_get(instr, 1)),
                ));
            }

            // Binary operations, all implemented with same name as mnemonic.
            Paddsb | Paddsw | Paddusb | Pmullw | Psrlw | Packuswb | Psubusb | Psubw | Psraw => {
                let func = instr_name(instr);
                self.line(self.mmx_set(
                    instr,
                    0,
                    format!(
                        "{func}({}, {})",
                        self.mmx_get(instr, 0),
                        self.mmx_get(instr, 1)
                    ),
                ));
            }

            // Punpcklbw special because it only reads 4 bytes of memory.
            Punpcklbw => {
                self.line(self.mmx_set(
                    instr,
                    0,
                    format!(
                        "punpcklbw({}, {})",
                        self.mmx_get_32(instr, 0),
                        self.mmx_get_32(instr, 1)
                    ),
                ));
            }

            Emms => {
                self.line("// no-op");
            }

            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_memory_operands_use_the_mmx_operand_width() {
        let mut state = crate::State {
            module: crate::Module::Windows(Default::default()),
            ..Default::default()
        };
        let mut codegen = CodeGen::new(&mut state, false);
        let mut decoder = iced_x86::Decoder::new(
            32,
            &[0x0f, 0xed, 0x00, 0x0f, 0x60, 0x00],
            iced_x86::DecoderOptions::NONE,
        );
        assert!(codegen.codegen_mmx(&decoder.decode())); // paddsw mm0, [eax]
        assert!(codegen.codegen_mmx(&decoder.decode())); // punpcklbw mm0, [eax]
        assert!(codegen.buf.contains("read::<u64>(ctx.cpu.regs.eax)"));
        assert!(codegen.buf.contains("read::<u32>(ctx.cpu.regs.eax)"));
    }

    #[test]
    fn movd_dispatches_only_the_mmx_encoding_to_mmx() {
        let mut state = crate::State::default();
        let mut codegen = CodeGen::new(&mut state, false);
        let mut decoder = iced_x86::Decoder::new(
            32,
            &[0x0f, 0x6e, 0xf0, 0x66, 0x0f, 0x6e, 0xf0],
            iced_x86::DecoderOptions::NONE,
        );
        assert!(codegen.codegen_mmx(&decoder.decode())); // movd mm6, eax
        assert!(!codegen.codegen_mmx(&decoder.decode())); // movd xmm6, eax
    }
}
