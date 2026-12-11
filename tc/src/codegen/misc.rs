use crate::codegen::{CodeGen, get_mem, get_reg, instr_name, op_size};

impl<'a> CodeGen<'a> {
    pub fn codegen_misc(&mut self, instr: &iced_x86::Instruction) -> bool {
        use iced_x86::Mnemonic::*;
        match instr.mnemonic() {
            Push => {
                let func = match op_size(instr, 0) {
                    16 => "push16",
                    32 => "push32",
                    _ => return false,
                };
                self.line(format!("ctx.{func}({});", self.get_op(instr, 0)));
            }
            Pop => {
                let func = match op_size(instr, 0) {
                    16 => "pop16",
                    32 => "pop32",
                    _ => return false,
                };
                self.line(format!("let x = ctx.{func}();"));
                self.line(self.set_op(instr, 0, "x".into()))
            }
            Pushad => self.line("ctx.pushad();"),
            Popad => self.line("ctx.popad();"),
            Mov => {
                let value = self.get_op(instr, 1);
                let segment_move = instr.op0_register().is_segment_register()
                    || instr.op1_register().is_segment_register();
                let value = if segment_move && op_size(instr, 0) != op_size(instr, 1) {
                    // Moves between segment and general registers can widen
                    // or truncate the 16-bit selector.
                    format!("{value} as _")
                } else {
                    value
                };
                self.line(self.set_op(instr, 0, value));
            }

            Cmovo | Cmovno | Cmovb | Cmovae | Cmove | Cmovne | Cmovbe | Cmova | Cmovs | Cmovns
            | Cmovp | Cmovnp | Cmovl | Cmovge | Cmovle | Cmovg => {
                let condition = match instr.mnemonic() {
                    Cmovo => "flags.contains(Flags::OF)",
                    Cmovno => "!flags.contains(Flags::OF)",
                    Cmovb => "flags.contains(Flags::CF)",
                    Cmovae => "!flags.contains(Flags::CF)",
                    Cmove => "flags.contains(Flags::ZF)",
                    Cmovne => "!flags.contains(Flags::ZF)",
                    Cmovbe => "flags.intersects(Flags::CF | Flags::ZF)",
                    Cmova => "!flags.intersects(Flags::CF | Flags::ZF)",
                    Cmovs => "flags.contains(Flags::SF)",
                    Cmovns => "!flags.contains(Flags::SF)",
                    Cmovp => "flags.contains(Flags::PF)",
                    Cmovnp => "!flags.contains(Flags::PF)",
                    Cmovl => "flags.contains(Flags::SF) != flags.contains(Flags::OF)",
                    Cmovge => "flags.contains(Flags::SF) == flags.contains(Flags::OF)",
                    Cmovle => {
                        "flags.contains(Flags::ZF) || flags.contains(Flags::SF) != flags.contains(Flags::OF)"
                    }
                    Cmovg => {
                        "!flags.contains(Flags::ZF) && flags.contains(Flags::SF) == flags.contains(Flags::OF)"
                    }
                    _ => unreachable!(),
                };
                // A memory source is read even when the condition is false.
                self.line("{");
                self.line(format!("let source = {};", self.get_op(instr, 1)));
                self.line("let flags = &ctx.cpu.flags;");
                self.line(format!("if {condition} {{"));
                self.line(self.set_op(instr, 0, "source".to_string()));
                self.line("}}");
            }
            Sete | Setne | Setg | Setge | Setl | Setle | Seta | Setae | Setb | Setbe | Sets
            | Setns | Seto | Setno | Setp | Setnp => {
                self.line(self.set_op(instr, 0, format!("ctx.{}()", instr_name(instr))))
            }

            Cmp => {
                let op0 = self.get_op(instr, 0);
                let op1 = self.get_op(instr, 1);
                self.line(format!("sub({op0}, {op1}, &mut ctx.cpu.flags);"));
            }
            Test => {
                self.line(format!(
                    "and({}, {}, &mut ctx.cpu.flags);",
                    self.get_op(instr, 0),
                    self.get_op(instr, 1)
                ));
            }

            Lea => {
                // Note: in 16-bit mode lea ignores segment registers.
                let addr = self.gen_addr_offset(instr);
                self.line(self.set_op(instr, 0, addr));
            }

            Movzx => {
                self.line(self.set_op(instr, 0, format!("{} as _", self.get_op(instr, 1))));
            }
            Movsx => {
                let read = format!(
                    "{read} as i{src} as i{dst} as u{dst}",
                    read = self.get_op(instr, 1),
                    src = op_size(instr, 1),
                    dst = op_size(instr, 0)
                );
                self.line(self.set_op(instr, 0, read));
            }

            Leave => self.line("ctx.leave();"),
            Enter => {
                assert!(instr.op1_kind() == iced_x86::OpKind::Immediate8_2nd);
                let op1 = instr.immediate8_2nd();
                self.line(format!("ctx.enter({}, {:x});", self.get_op(instr, 0), op1));
            }

            Xchg => {
                self.line(format!("let t = {};", self.get_op(instr, 0)));
                self.line(self.set_op(instr, 0, self.get_op(instr, 1)));
                self.line(self.set_op(instr, 1, "t".into()));
            }
            Bswap => {
                self.line(self.set_op(instr, 0, format!("{}.swap_bytes()", self.get_op(instr, 0))))
            }
            Nop => {}
            // x87 exception sync; our FPU never raises.
            Wait => {}

            Not => self.line(self.set_op(instr, 0, format!("!{}", self.get_op(instr, 0)))),

            Int => {
                assert!(instr.op0_kind() == iced_x86::OpKind::Immediate8);
                // A misidentified code pointer can land us on an `int` in
                // non-DOS code, where there's nothing to call.
                if self.module.is_dos() {
                    self.line(format!(
                        "dos::int(ctx, {:#x}, {:#x})",
                        instr.next_ip32(),
                        instr.immediate8()
                    ));
                } else {
                    self.todo(format!("int {:#x}", instr.immediate8()));
                }
            }
            Int3 | Cmpxchg | Xgetbv | Div => self.todo(instr_name(instr)),

            Cpuid => self.line("ctx.cpuid();"),
            Rdtsc => {
                let platform = if self.module.is_dos() {
                    "dos"
                } else {
                    "winapi"
                };
                self.line(format!("ctx.rdtsc({platform}::read_timestamp_counter());"));
            }

            Bt | Bts | Btr | Btc => {
                use iced_x86::OpKind::{Memory, Register};
                if instr.has_lock_prefix() {
                    self.todo(format!("atomic {instr}"));
                    return true;
                }
                let size = op_size(instr, 0);
                let register_index = instr.op1_kind() == Register;
                let index = self.get_op(instr, 1);
                self.line("{");
                if register_index {
                    self.line(format!("let index = ({index} as i{size}) as i32;"));
                } else {
                    self.line(format!("let index = {index} as i32;"));
                }
                let memory = instr.op0_kind() == Memory;
                let operand = if memory {
                    let mut addr = self.gen_addr_offset(instr);
                    if register_index {
                        // Memory bit strings use a signed bit index, which can select a
                        // different operand-sized word on either side of the base address.
                        let bytes = size / 8;
                        let bits = self.module.bitness();
                        addr = format!(
                            "({addr}).wrapping_add((index.div_euclid({size}) * {bytes}) as u{bits})"
                        );
                    }
                    if self.module.segment_addressed() {
                        let segment = super::reg_name(instr.memory_segment());
                        addr = format!("segofs(ctx.cpu.regs.get_{segment}(), {addr})");
                    }
                    self.line(format!("let address = {addr};"));
                    get_mem(format!("u{size}"), "address".into())
                } else {
                    self.get_op(instr, 0)
                };
                self.line(format!("let mask = 1u{size} << index.rem_euclid({size});"));
                self.line(format!("let operand = {operand};"));
                self.line("ctx.cpu.flags.set(Flags::CF, operand & mask != 0);");
                let update = match instr.mnemonic() {
                    Bt => None,
                    Bts => Some("operand | mask"),
                    Btr => Some("operand & !mask"),
                    Btc => Some("operand ^ mask"),
                    _ => unreachable!(),
                };
                if let Some(update) = update {
                    self.line(if memory {
                        super::set_mem(format!("u{size}"), "address".into(), update.into())
                    } else {
                        self.set_op(instr, 0, update.into())
                    });
                }
                self.line("}");
            }

            Pushf => self.line("ctx.push16(ctx.cpu.flags.bits() as u16);"),
            Pushfd => self.line("ctx.push32(ctx.cpu.flags.bits());"),
            Popf => {
                self.line("let flags = ctx.pop16();");
                self.line("ctx.cpu.flags = Flags::from_bits_retain((ctx.cpu.flags.bits() & 0xFFFF_0000) | flags as u32);");
            }
            Popfd => {
                // Keep bits we don't model (like ID, bit 21) so that the usual
                // "can I toggle ID?" probe for cpuid support sees them again.
                self.line("let flags = ctx.pop32();");
                self.line("ctx.cpu.flags = Flags::from_bits_retain(flags);");
            }

            // CBW/CWDE: sign extend to next larger ax
            Cbw => self.line("ctx.cpu.regs.set_ax(ctx.cpu.regs.get_al() as i8 as i16 as u16);"),
            Cwde => self.line("ctx.cpu.regs.eax = ctx.cpu.regs.get_ax() as i16 as i32 as u32;"),

            // CWD/CDQ: sign extend to dx:ax
            Cwd => self.line("ctx.cpu.regs.set_dx_ax(ctx.cpu.regs.get_ax() as i16 as i32 as u32);"),
            Cdq => self.line("ctx.cpu.regs.set_edx_eax(ctx.cpu.regs.eax as i32 as i64 as u64);"),

            Stc | Clc | Std | Cld | Sahf => {
                self.line(format!("{}(ctx);", instr_name(instr)));
            }

            Cli | Sti => {
                self.line(format!("ctx.{}();", instr_name(instr)));
            }

            In | Out if !self.module.is_dos() => {
                self.todo("Port I/O in a Win32 guest".into());
            }
            In => {
                assert_eq!(instr.op_count(), 2);

                self.line(format!(
                    "let input = dos::in_(ctx, {} as u16);",
                    self.get_op(instr, 1)
                ));
                self.line(self.set_op(instr, 0, "input".into()));
            }
            Out => {
                assert_eq!(instr.op_count(), 2);
                let port = if instr.op0_kind() == iced_x86::OpKind::Immediate8 {
                    // The Imm8 form can only reference the first 256 ports, but otherwise it's the same call.
                    format!("{:#x}u16", instr.immediate8())
                } else {
                    self.get_op(instr, 0)
                };
                self.line(format!("dos::out(ctx, {port}, {});", self.get_op(instr, 1)));
            }

            Lds | Les | Lfs | Lgs | Lss => {
                assert_eq!(instr.op_count(), 2);
                if self.module.bitness() != 16 {
                    // Usually a junk block from a misidentified code pointer.
                    self.todo(instr_name(instr));
                    return true;
                }
                self.line(format!(
                    "let ptr = {};",
                    get_mem("u32".into(), self.gen_addr(instr)),
                ));
                self.line(format!(
                    "ctx.cpu.regs.{} = (ptr >> 16) as u16;",
                    match instr.mnemonic() {
                        Lds => "ds",
                        Les => "es",
                        Lfs => "fs",
                        Lgs => "gs",
                        Lss => "ss",
                        _ => unreachable!(),
                    }
                ));
                self.line(self.set_op(instr, 0, "ptr as u16".into()));
            }

            Xlatb => self.line(format!("ctx.xlat({});", get_reg(instr.memory_segment()))),

            _ => return false,
        }
        true
    }
}
