use crate::codegen::{CodeGen, flag_writes, get_reg, instr_name, op_size};

impl<'a> CodeGen<'a> {
    /// Emit the result and only the `live` flag writes of an arith/logic
    /// op — `res` is a u{bits}-typed value expression for the already-
    /// computed result, `x`/`y` the operands. `kind` is one of
    /// "add"/"sub"/"and"/"or"/"xor"/"inc"/"dec"/"neg". This is the
    /// partially-dead-flags fast path: only the flag sets a later read may
    /// observe are emitted, so a `cmp`+`jne` costs `subs`+one `csel`
    /// instead of the full six-flag computation.
    pub fn emit_live_flag_sets(
        &mut self,
        kind: &str,
        x: &str,
        y: &str,
        res: &str,
        bits: usize,
        live: u32,
    ) {
        use iced_x86::RflagsBits as RF;
        let sign = bits - 1;
        let uty = format!("u{bits}");
        let emit = |this: &mut Self, flag: u32, name: &str, cond: String| {
            if live & flag != 0 {
                this.line(format!("ctx.cpu.flags.set(Flags::{name}, {cond});"));
            }
        };
        let (cf, af, of) = match kind {
            "add" => (
                format!("({res}) < ({x})"),
                format!("((({x}) ^ ({y}) ^ ({res})) & 0x10{uty}) != 0"),
                format!("((({x}) ^ !({y})) & (({x}) ^ ({res}))) >> {sign} != 0"),
            ),
            "sub" => (
                format!("({x}) < ({y})"),
                format!("((({x}) ^ ({y}) ^ ({res})) & 0x10{uty}) != 0"),
                format!("((({x}) ^ ({y})) & (({x}) ^ ({res}))) >> {sign} != 0"),
            ),
            "neg" => (
                format!("({res}) != 0"),
                format!("(({y}) & 0xf{uty}) != 0"),
                format!("({res}) == {:#x}{uty}", 1usize << sign),
            ),
            "inc" => (
                String::new(), // CF preserved, never written
                format!("(({res}) & 0xf{uty}) == 0"),
                format!("({res}) == {:#x}{uty}", 1usize << sign),
            ),
            "dec" => (
                String::new(),
                format!("(({x}) & 0xf{uty}) == 0"),
                format!("({res}) == {:#x}{uty}", (1usize << sign) - 1),
            ),
            // Logic ops write 0 to CF/OF; AF is undefined and absent from
            // the write set, so it can never appear in `live`.
            "and" | "or" | "xor" => ("false".into(), String::new(), "false".into()),
            _ => unreachable!("emit_live_flag_sets: {kind}"),
        };
        emit(self, RF::CF, "CF", cf);
        emit(self, RF::AF, "AF", af);
        emit(self, RF::ZF, "ZF", format!("({res}) == 0"));
        emit(self, RF::SF, "SF", format!("(({res}) >> {sign}) != 0"));
        emit(self, RF::OF, "OF", of);
        emit(
            self,
            RF::PF,
            "PF",
            format!("(({res}) as u8).count_ones() % 2 == 0"),
        );
    }

    /// Emit the tail of a divide-error (#DE, vector 0) trap. Real-mode code
    /// dispatches through the DOS interrupt vector; flat code has no IDT, so
    /// the trap is an explicit failure like other unhandled interrupts.
    pub(crate) fn divide_error(&self, instr: &iced_x86::Instruction) -> String {
        if self.module.is_dos() {
            // #DE is a fault: the pushed return address is the faulting
            // instruction itself.
            format!("return dos::int(ctx, {:#x}, 0x0)", instr.ip16())
        } else {
            format!("unhandled_interrupt(0x0, {:#x})", instr.ip32())
        }
    }

    pub fn codegen_math(&mut self, instr: &iced_x86::Instruction) -> bool {
        use iced_x86::Mnemonic::*;
        match instr.mnemonic() {
            // Binary operations.
            And | Or | Add | Sub | Sbb | Xor | Shl | Sal | Shr | Sar | Rol | Ror | Rcl | Rcr => {
                assert_eq!(instr.op_count(), 2);
                let func = if instr.mnemonic() == Sal {
                    "shl".to_string()
                } else {
                    instr_name(instr)
                };
                let op0 = self.get_op(instr, 0);
                let op1 = self.get_op(instr, 1);
                let live = self.flags_live;
                // When this op's flag writes are provably dead the plain
                // Rust operator is enough — the helpers only differ in the
                // flag computation.
                if live == 0 {
                    // x86 masks the count to 5 bits at every operand width;
                    // wrapping_sh* masks by the Rust type width instead, so
                    // sub-32-bit operands must widen before shifting.
                    let w = op_size(instr, 0);
                    let expr = match func.as_str() {
                        "add" => format!("({op0}).wrapping_add({op1})"),
                        "sub" => format!("({op0}).wrapping_sub({op1})"),
                        "and" => format!("({op0}) & ({op1})"),
                        "or" => format!("({op0}) | ({op1})"),
                        "xor" => format!("({op0}) ^ ({op1})"),
                        "shl" if w == 32 => format!("({op0}).wrapping_shl(({op1}) as u32)"),
                        "shl" => format!("(({op0}) as u32).wrapping_shl(({op1}) as u32) as u{w}"),
                        "shr" if w == 32 => format!("({op0}).wrapping_shr(({op1}) as u32)"),
                        "shr" => format!("(({op0}) as u32).wrapping_shr(({op1}) as u32) as u{w}"),
                        "sar" if w == 32 => {
                            format!("(({op0}) as i32).wrapping_shr(({op1}) as u32) as u32")
                        }
                        "sar" => {
                            format!(
                                "((({op0}) as i{w}) as i32).wrapping_shr(({op1}) as u32) as u{w}"
                            )
                        }
                        "rol" => format!("({op0}).rotate_left(({op1}) as u32)"),
                        "ror" => format!("({op0}).rotate_right(({op1}) as u32)"),
                        _ => format!("{func}({op0}, {op1}, &mut ctx.cpu.flags)"),
                    };
                    self.line(self.set_op(instr, 0, expr));
                } else if live & flag_writes(instr) != flag_writes(instr)
                    && matches!(func.as_str(), "add" | "sub" | "and" | "or" | "xor")
                {
                    // Partially-live flags: the result plus only the flag
                    // sets a later read may observe.
                    let base = match func.as_str() {
                        "add" => format!("({op0}).wrapping_add({op1})"),
                        "sub" => format!("({op0}).wrapping_sub({op1})"),
                        "and" => format!("({op0}) & ({op1})"),
                        "or" => format!("({op0}) | ({op1})"),
                        "xor" => format!("({op0}) ^ ({op1})"),
                        _ => unreachable!(),
                    };
                    self.line(format!("let res = {base};"));
                    self.emit_live_flag_sets(&func, &op0, &op1, "res", op_size(instr, 0), live);
                    self.line(self.set_op(instr, 0, "res".into()));
                } else {
                    self.line(self.set_op(
                        instr,
                        0,
                        format!("{func}({op0}, {op1}, &mut ctx.cpu.flags)"),
                    ));
                }
            }

            Adc => {
                assert_eq!(instr.op_count(), 2);
                let op0 = self.get_op(instr, 0);
                let op1 = self.get_op(instr, 1);
                self.line("let carry = ctx.cpu.flags.contains(Flags::CF) as u32;");
                self.line(self.set_op(
                    instr,
                    0,
                    format!("addc({op0}, {op1}, carry as _, &mut ctx.cpu.flags)"),
                ));
            }

            Shld | Shrd => {
                assert_eq!(instr.op_count(), 3);
                let op0 = self.get_op(instr, 0);
                let op1 = self.get_op(instr, 1);
                let op2 = self.get_op(instr, 2);
                let op = match (instr.mnemonic(), op_size(instr, 0)) {
                    (Shld, 16) => "shld16",
                    (Shrd, 16) => "shrd16",
                    (Shld, 32) => "shld",
                    (Shrd, 32) => "shrd",
                    (mnemonic, size) => unreachable!("{mnemonic:?} with {size}-bit operand"),
                };
                self.line(self.set_op(
                    instr,
                    0,
                    format!("{op}({op0}, {op1}, {op2}, &mut ctx.cpu.flags)"),
                ));
            }

            Mul => {
                assert_eq!(instr.op_count(), 1);
                let size = op_size(instr, 0);
                let size2 = size * 2;
                let x = match size {
                    8 => get_reg(iced_x86::Register::AL),
                    16 => get_reg(iced_x86::Register::AX),
                    32 => get_reg(iced_x86::Register::EAX),
                    _ => unreachable!(),
                };
                self.line(format!(
                    "let res = mul({x} as u{size2}, {} as u{size2}, &mut ctx.cpu.flags);",
                    self.get_op(instr, 0)
                ));
                match size {
                    8 => self.line("ctx.cpu.regs.set_ax(res);"),
                    16 => self.line("ctx.cpu.regs.set_dx_ax(res);"),
                    32 => self.line("ctx.cpu.regs.set_edx_eax(res);"),
                    _ => unreachable!(),
                }
            }

            Div => {
                assert_eq!(instr.op_count(), 1);
                let size = op_size(instr, 0);
                let size2 = size * 2;
                let x = match size {
                    8 => get_reg(iced_x86::Register::AX),
                    16 => "ctx.cpu.regs.get_dx_ax()".to_string(),
                    32 => "ctx.cpu.regs.get_edx_eax()".to_string(),
                    _ => unreachable!(),
                };
                let y = format!("{} as u{size2}", self.get_op(instr, 0));
                let trap = self.divide_error(instr);
                self.line(format!("let dividend = {x};"));
                self.line(format!("let divisor = {y};"));
                self.line(format!(
                    "if divisor == 0 || dividend / divisor > u{size}::MAX as u{size2} {{ {trap}; }}"
                ));
                self.line("let (quot, rem) = div(dividend, divisor);");
                match size {
                    8 => {
                        self.line("ctx.cpu.regs.set_al(quot as u8);");
                        self.line("ctx.cpu.regs.set_ah(rem as u8);");
                    }
                    16 => {
                        self.line("ctx.cpu.regs.set_ax(quot as u16);");
                        self.line("ctx.cpu.regs.set_dx(rem as u16);");
                    }
                    32 => {
                        self.line("ctx.cpu.regs.eax = quot as u32;");
                        self.line("ctx.cpu.regs.edx = rem as u32;");
                    }
                    _ => unreachable!(),
                }
            }

            Imul => {
                let size = op_size(instr, 0);
                if instr.op_count() == 1 {
                    // one-op imul has different in/out reg and overflow behavior from others
                    let x = match size {
                        8 => get_reg(iced_x86::Register::AL),
                        16 => get_reg(iced_x86::Register::AX),
                        32 => get_reg(iced_x86::Register::EAX),
                        _ => unreachable!(),
                    };
                    let y = self.get_op(instr, 0);
                    let res = format!("imul1_{size}({x}, {y}, &mut ctx.cpu.flags)");
                    match size {
                        8 => self.line(format!("ctx.cpu.regs.set_ax({res});")),
                        16 => self.line(format!("ctx.cpu.regs.set_dx_ax({res});")),
                        32 => self.line(format!("ctx.cpu.regs.set_edx_eax({res});")),
                        _ => unreachable!(),
                    }
                } else {
                    let (x, y) = match instr.op_count() {
                        2 => {
                            assert_eq!(op_size(instr, 0), op_size(instr, 1));
                            (self.get_op(instr, 0), self.get_op(instr, 1))
                        }
                        3 => {
                            assert_eq!(op_size(instr, 0), op_size(instr, 1));
                            assert_eq!(op_size(instr, 1), op_size(instr, 2));
                            (self.get_op(instr, 1), self.get_op(instr, 2))
                        }
                        _ => unreachable!(),
                    };
                    self.line(self.set_op(
                        instr,
                        0,
                        format!("imul2_{size}({x}, {y}, &mut ctx.cpu.flags)"),
                    ));
                }
            }

            Idiv => {
                assert_eq!(instr.op_count(), 1);
                let size = op_size(instr, 0);
                let size2 = size * 2;
                let x = match size {
                    8 => "ctx.cpu.regs.get_ax() as i16".to_string(),
                    16 => "ctx.cpu.regs.get_dx_ax() as i32".to_string(),
                    32 => "ctx.cpu.regs.get_edx_eax() as i64".to_string(),
                    _ => unreachable!(),
                };
                let y = format!("{} as i{size} as i{size2}", self.get_op(instr, 0));
                let trap = self.divide_error(instr);
                self.line(format!("let x = {x};"));
                self.line(format!("let y = {y};"));
                self.line(format!(
                    "let Some((quot, rem)) = x.checked_div(y).zip(x.checked_rem(y)) else {{ {trap}; }};"
                ));
                self.line(format!(
                    "if quot < i{size}::MIN as i{size2} || quot > i{size}::MAX as i{size2} {{ {trap}; }}"
                ));
                let quot = format!("quot as i{size} as u{size}");
                let rem = format!("rem as i{size} as u{size}");
                match size {
                    8 => {
                        self.line(format!("ctx.cpu.regs.set_al({quot});"));
                        self.line(format!("ctx.cpu.regs.set_ah({rem});"));
                    }
                    16 => {
                        self.line(format!("ctx.cpu.regs.set_ax({quot});"));
                        self.line(format!("ctx.cpu.regs.set_dx({rem});"));
                    }
                    32 => {
                        self.line(format!("ctx.cpu.regs.eax = {quot};"));
                        self.line(format!("ctx.cpu.regs.edx = {rem};"));
                    }
                    _ => unreachable!(),
                }
            }

            Neg | Dec | Inc => {
                let live = self.flags_live;
                let w = flag_writes(instr);
                let kind = match instr.mnemonic() {
                    Neg => "neg",
                    Dec => "dec",
                    _ => "inc",
                };
                if live != 0 && live & w != w {
                    let op0 = self.get_op(instr, 0);
                    let res = match instr.mnemonic() {
                        Neg => format!("({op0}).wrapping_neg()"),
                        Dec => format!("({op0}).wrapping_sub(1)"),
                        _ => format!("({op0}).wrapping_add(1)"),
                    };
                    self.line(format!("let res = {res};"));
                    // `x` is the original operand; neg's formulas use it as `y`.
                    let (x, y) = if kind == "neg" {
                        ("0", op0.as_str())
                    } else {
                        (op0.as_str(), "")
                    };
                    self.emit_live_flag_sets(kind, x, y, "res", op_size(instr, 0), live);
                    self.line(self.set_op(instr, 0, "res".into()));
                } else {
                    self.line(self.set_op(
                        instr,
                        0,
                        if live == 0 {
                            match instr.mnemonic() {
                                Neg => format!("({}).wrapping_neg()", self.get_op(instr, 0)),
                                Dec => format!("({}).wrapping_sub(1)", self.get_op(instr, 0)),
                                _ => format!("({}).wrapping_add(1)", self.get_op(instr, 0)),
                            }
                        } else {
                            format!("{kind}({}, &mut ctx.cpu.flags)", self.get_op(instr, 0))
                        },
                    ));
                }
            }

            _ => return false,
        }
        true
    }
}
