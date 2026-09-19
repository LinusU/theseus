use crate::{
    Instr,
    codegen::{CodeGen, Tail, get_reg, instr_name, is_memory_op, reg_size},
    gather::IP,
};

impl<'a> CodeGen<'a> {
    /// Codegen the Tail for a jump to an statically known address.
    fn resolve_jmp(&mut self, ip: IP, from: u32) -> Tail {
        self.resolve_tail(ip, from)
    }

    fn jmp_target(&mut self, instr: &Instr) -> (Option<String>, Option<String>, Tail) {
        assert_eq!(instr.iced.op_count(), 1);
        let mut extra: Option<String> = None;
        let mut seg: Option<String> = None;
        let cont: Tail;
        match instr.iced.op0_kind() {
            iced_x86::OpKind::NearBranch16 => {
                let ip = instr.ip.with_local(instr.iced.near_branch16() as u32);
                cont = self.resolve_jmp(ip, instr.ip.to_addr());
            }
            iced_x86::OpKind::NearBranch32 => {
                let ip = instr.ip.with_local(instr.iced.near_branch32());
                cont = self.resolve_jmp(ip, instr.ip.to_addr());
            }
            iced_x86::OpKind::FarBranch16 => {
                // In a flat module the selector has base 0; the target is
                // the offset in the flat code segment.
                let ip = if self.module.segment_addressed() {
                    IP::Seg((instr.iced.far_branch_selector(), instr.iced.far_branch16()).into())
                } else {
                    IP::Flat(instr.iced.far_branch16() as u32)
                };
                seg = Some(format!("{:#x}", instr.iced.far_branch_selector()));
                cont = self.resolve_jmp(ip, instr.ip.to_addr());
            }
            iced_x86::OpKind::FarBranch32 => {
                let ip = if self.module.segment_addressed() {
                    IP::Seg(
                        (
                            instr.iced.far_branch_selector(),
                            instr.iced.far_branch32() as u16,
                        )
                            .into(),
                    )
                } else {
                    IP::Flat(instr.iced.far_branch32())
                };
                seg = Some(format!("{:#x}", instr.iced.far_branch_selector()));
                cont = self.resolve_jmp(ip, instr.ip.to_addr());
            }
            k if is_memory_op(k) => {
                // If it's like `jmp [someaddr]` where someaddr is in the IAT, resolve it directly.
                // (Note that `call [someaddr@IAT]` is generated as a direct function call.)
                if let Some(func) = &instr.hint {
                    return (None, None, Tail::Fn(func.clone()));
                }

                let addr = self.gen_addr(&instr.iced);
                match instr.iced.memory_size() {
                    iced_x86::MemorySize::SegPtr16 => {
                        extra = Some(format!("let addr = __mem.read::<SegOfs>({addr});"));
                        seg = Some("addr.seg".into());
                        cont = Tail::Dyn("ctx.indirect16(addr)".into());
                    }
                    iced_x86::MemorySize::WordOffset => {
                        extra = Some(format!("let addr = __mem.read::<u16>({addr});"));
                        cont = if self.module.bitness() == 16 {
                            Tail::Dyn("ctx.indirect16((ctx.cpu.regs.cs, addr).into())".into())
                        } else {
                            // A 16-bit operand in flat code is an offset in
                            // the flat code segment, not a segment pair.
                            Tail::Dyn("ctx.indirect(addr as u32)".into())
                        };
                    }
                    iced_x86::MemorySize::DwordOffset => {
                        extra = Some(format!("let addr = __mem.read::<u32>({addr});"));
                        cont = Tail::Dyn("ctx.indirect32(addr)".into());
                    }
                    iced_x86::MemorySize::SegPtr32 => {
                        extra = Some(format!(
                            "let addr = __mem.read::<u32>({addr}); let seg = __mem.read::<u16>(({addr}).wrapping_add(4u32));"
                        ));
                        seg = Some("seg".into());
                        cont = Tail::Dyn("ctx.indirect32(addr)".into());
                    }
                    s => {
                        cont = Tail::Dyn(format!(
                            "panic!(\"unhandled control-flow memory size: {:?}\")",
                            s
                        ))
                    }
                }
            }
            iced_x86::OpKind::Register => {
                let reg = instr.iced.op0_register();
                let expr = get_reg(reg);
                if self.module.bitness() == 16 {
                    cont = Tail::Dyn(format!("ctx.indirect16((ctx.cpu.regs.cs, {expr}).into())"));
                } else if reg_size(reg) == 32 {
                    cont = Tail::Dyn(format!("ctx.indirect({expr})"));
                } else {
                    // The operand-size prefix can select a 16-bit register in
                    // flat code, so zero-extend to the flat address width.
                    cont = Tail::Dyn(format!("ctx.indirect({expr} as u32)"));
                }
            }
            k => panic!("unhandled control-flow operand kind: {:?}", k),
        }
        (extra, seg, cont)
    }

    /// Emit a LOOP-family counter decrement and return the branch's taken
    /// condition expression. Shared by the terminator and the merged-chain
    /// interior-boundary paths.
    fn loop_cond(&mut self, instr: &Instr) -> String {
        use iced_x86::Mnemonic::*;
        let cx = matches!(
            instr.iced.code(),
            iced_x86::Code::Loop_rel8_16_CX
                | iced_x86::Code::Loop_rel8_32_CX
                | iced_x86::Code::Loope_rel8_16_CX
                | iced_x86::Code::Loope_rel8_32_CX
                | iced_x86::Code::Loopne_rel8_16_CX
                | iced_x86::Code::Loopne_rel8_32_CX
        );
        let counter = if cx {
            self.line("let count = ctx.cpu.regs.get_cx().wrapping_sub(1);");
            self.line("ctx.cpu.regs.set_cx(count);");
            "count as u32"
        } else {
            self.line("ctx.cpu.regs.ecx = ctx.cpu.regs.ecx.wrapping_sub(1);");
            "ctx.cpu.regs.ecx"
        };
        match instr.iced.mnemonic() {
            Loop => format!("{counter} != 0"),
            Loope => format!("{counter} != 0 && ctx.cpu.flags.contains(Flags::ZF)"),
            Loopne => format!("{counter} != 0 && !ctx.cpu.flags.contains(Flags::ZF)"),
            _ => unreachable!(),
        }
    }

    /// Emit both arms of a conditional branch: `cond` inline, each target a
    /// chained tail call (or a `Cont` when it resolves at runtime).
    fn emit_branch(&mut self, cond: &str, taken: Tail, next: Tail) {
        self.line(format!("if {cond} {{"));
        self.emit_tail(taken);
        self.line("} else {");
        self.emit_tail(next);
        self.line("}");
    }

    /// The flag/counter condition a conditional branch tests, as a Rust
    /// expression on `ctx`.
    fn branch_cond(instr: &Instr) -> &'static str {
        use iced_x86::Mnemonic::*;
        match instr.iced.mnemonic() {
            Je => "ctx.cpu.flags.contains(Flags::ZF)",
            Jne => "!ctx.cpu.flags.contains(Flags::ZF)",
            Jb => "ctx.cpu.flags.contains(Flags::CF)",
            Jae => "!ctx.cpu.flags.contains(Flags::CF)",
            Js => "ctx.cpu.flags.contains(Flags::SF)",
            Jns => "!ctx.cpu.flags.contains(Flags::SF)",
            Jo => "ctx.cpu.flags.contains(Flags::OF)",
            Jno => "!ctx.cpu.flags.contains(Flags::OF)",
            Jp => "ctx.cpu.flags.contains(Flags::PF)",
            Jnp => "!ctx.cpu.flags.contains(Flags::PF)",
            Ja => "!ctx.cpu.flags.contains(Flags::CF) && !ctx.cpu.flags.contains(Flags::ZF)",
            Jbe => "ctx.cpu.flags.contains(Flags::CF) || ctx.cpu.flags.contains(Flags::ZF)",
            Jl => "ctx.cpu.flags.contains(Flags::SF) != ctx.cpu.flags.contains(Flags::OF)",
            Jge => "ctx.cpu.flags.contains(Flags::SF) == ctx.cpu.flags.contains(Flags::OF)",
            Jg => {
                "!ctx.cpu.flags.contains(Flags::ZF) && ctx.cpu.flags.contains(Flags::SF) == ctx.cpu.flags.contains(Flags::OF)"
            }
            Jle => {
                "ctx.cpu.flags.contains(Flags::ZF) || ctx.cpu.flags.contains(Flags::SF) != ctx.cpu.flags.contains(Flags::OF)"
            }
            Jcxz => "ctx.cpu.regs.get_cx() == 0",
            Jecxz => "ctx.cpu.regs.ecx == 0",
            m => panic!("unhandled conditional-branch mnemonic: {m:?}"),
        }
    }

    pub fn codegen_control_flow(&mut self, instr: &Instr) -> bool {
        use iced_x86::Mnemonic::*;
        match instr.iced.mnemonic() {
            Jmp => {
                let (extra, seg, tail) = self.jmp_target(instr);
                if let Some(extra) = extra {
                    self.line(extra);
                }
                if let Some(seg) = seg {
                    self.line(format!("ctx.cpu.regs.cs = {seg};"));
                }
                self.emit_tail(tail);
            }
            Call => {
                if let Some(func) = &instr.hint {
                    self.line(format!(
                        "ctx.call_builtin({:#x}, {func});",
                        instr.next_ip().local()
                    ));
                } else {
                    let (extra, seg, tail) = self.jmp_target(instr);
                    if let Some(extra) = extra {
                        self.line(extra);
                    }
                    // The operand-size prefix, not the module bitness, decides
                    // how many bytes of return address a call pushes.
                    let bitness = match instr.iced.code() {
                        iced_x86::Code::Call_rel16
                        | iced_x86::Code::Call_rm16
                        | iced_x86::Code::Call_ptr1616
                        | iced_x86::Code::Call_m1616 => 16,
                        _ => 32,
                    };
                    let ip = instr.next_ip().local();
                    let ret = if bitness == 16 {
                        format!("{ip:#x}u32 as u16")
                    } else {
                        format!("{ip:#x}")
                    };
                    if let Some(seg) = seg {
                        self.line(format!(
                            "ctx.callf{bitness}({ret}, {seg}, {})",
                            tail.into_cont()
                        ));
                    } else {
                        // `push32_flat` drops the dead real-mode stack path
                        // for Windows modules — see the `Push` emission.
                        let push = match (bitness, self.module.is_dos()) {
                            (32, false) => "push32_flat",
                            (32, true) => "push32",
                            (16, _) => "push16",
                            _ => unreachable!(),
                        };
                        self.line(format!("ctx.{push}({ret});"));
                        self.emit_tail(tail);
                    }
                }
            }
            Ret | Retf => {
                let n = match instr.iced.op_count() {
                    0 => 0,
                    1 => {
                        assert!(instr.iced.op0_kind() == iced_x86::OpKind::Immediate16);
                        instr.iced.immediate16()
                    }
                    _ => panic!("ret with unexpected operand count"),
                };
                // The operand-size prefix selects a 16-bit return even in a
                // 32-bit module, and vice versa in a 16-bit module.
                let bitness = match instr.iced.code() {
                    iced_x86::Code::Retnw
                    | iced_x86::Code::Retnw_imm16
                    | iced_x86::Code::Retfw
                    | iced_x86::Code::Retfw_imm16 => 16,
                    _ => 32,
                };
                // Near returns stay `Cont`-returns to the trampoline: the
                // popped address can be the `RETURN_FROM_X86` sentinel,
                // which `cpu_loop` must observe on the esp match without
                // invoking it. (Chaining them also measured flat-to-worse:
                // the inline expansion at 12.7k sites outweighs the saved
                // bounce.)
                let mut name = format!("{}{}", instr_name(&instr.iced), bitness);
                if !self.module.is_dos() && name == "ret32" {
                    name = "ret32_flat".into();
                }
                self.line(format!("ctx.{name}({n})"));
            }
            Iret | Iretd => {
                let bitness = match instr.iced.code() {
                    iced_x86::Code::Iretw => 16,
                    _ => 32,
                };
                self.line(format!("ctx.iret{bitness}()"));
            }
            Into => {
                self.line("if ctx.cpu.flags.contains(Flags::OF) {");
                if self.module.is_dos() {
                    // INTO is a trap: the pushed return address is the
                    // following instruction.
                    self.line(format!(
                        "return dos::int(ctx, {:#x}, 0x4);",
                        instr.next_ip().local()
                    ));
                } else {
                    self.line(format!(
                        "unhandled_interrupt(0x4, {:#x});",
                        instr.iced.ip32()
                    ));
                }
                self.line("}");
                let next = self.resolve_jmp(instr.next_ip(), instr.ip.to_addr());
                self.emit_tail(next);
            }
            Je | Jne | Jb | Js | Jns | Jo | Jno | Jp | Jnp | Ja | Jae | Jl | Jg | Jge | Jecxz
            | Jle | Jbe | Jcxz => {
                let cond = Self::branch_cond(instr);
                let next = self.resolve_jmp(instr.next_ip(), instr.ip.to_addr());
                let (None, None, taken) = self.jmp_target(instr) else {
                    panic!()
                };
                self.emit_branch(cond, taken, next);
            }
            // LOOP/LOOPE/LOOPNE share their mnemonics across address sizes;
            // the iced code's CX/ECX/RCX suffix picks the counter register,
            // which is the address-size attribute, not the module's mode.
            Loop | Loope | Loopne => {
                let cond = self.loop_cond(instr);
                let next = self.resolve_jmp(instr.next_ip(), instr.ip.to_addr());
                let (None, None, taken) = self.jmp_target(instr) else {
                    panic!()
                };
                self.emit_branch(&cond, taken, next);
            }

            _ => return false,
        }
        true
    }
}
