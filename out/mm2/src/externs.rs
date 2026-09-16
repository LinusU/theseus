#![allow(dead_code)]
use runtime::*;

/// SafeDisc `callf 0:0x8000` far call. The original target is the start of
/// the (encrypted) SafeDisc loader; it is dead in the cracked executable, so
/// treat it as a no-op far call that returns to the caller.
pub fn safedisc_8000(ctx: &mut Context) -> Cont {
    ctx.retf32(0)
}

/// 0x5a11b0 — scheduler queue-node demotion. The original reads its local
/// `[ebp-0xC]` — the lowest-priority secondary-circle pick — without
/// initializing it. When the secondary circle is full and no element has a
/// key <= the demoted node's, the pick keeps whatever stale stack value the
/// caller chain left, and `x5a0650` then drains a non-node object: under
/// Theseus that slot reliably holds a task entry, whose out-of-bounds `+0xC8`
/// pending read yields `jmp to unknown addr` crashes. The `test ecx,ecx; je`
/// guard at 0x5a126b shows an empty pick was meant to skip the drain; the
/// `mov [ebp-0xC],0` init is simply missing.
///
/// This override replicates the prologue block (0x5a11b0..0x5a11cc) with the
/// missing init added, performs the queue-select dispatch inline, and then
/// continues into the generated body at 0x5a11f1 (added as a tc entry point).
pub fn sched_demote(ctx: &mut Context) -> Cont {
    // 005a11b0 push ebp / mov ebp,esp / sub esp,10h
    ctx.push32(ctx.cpu.regs.ebp);
    ctx.cpu.regs.ebp = ctx.cpu.regs.esp;
    ctx.cpu.regs.esp = ctx.cpu.regs.esp.wrapping_sub(0x10);
    // 005a11b6 mov eax,[ebp+8]
    ctx.cpu.regs.eax = ctx
        .memory
        .read::<u32>(ctx.cpu.regs.ebp.wrapping_add(0x8u32));
    // 005a11b9 push ebx / push esi
    ctx.push32(ctx.cpu.regs.ebx);
    ctx.push32(ctx.cpu.regs.esi);
    // 005a11bb dec eax
    ctx.cpu.regs.eax = dec(ctx.cpu.regs.eax, &mut ctx.cpu.flags);
    // 005a11bc mov esi,ecx
    ctx.cpu.regs.esi = ctx.cpu.regs.ecx;
    // 005a11be cmp eax,4
    sub(ctx.cpu.regs.eax, 0x4u32, &mut ctx.cpu.flags);
    // 005a11c1 push edi
    ctx.push32(ctx.cpu.regs.edi);
    // 005a11c2 mov [ebp-10h],esi
    ctx.memory.write::<u32>(
        ctx.cpu.regs.ebp.wrapping_add(0xfffffff0u32),
        ctx.cpu.regs.esi,
    );
    // 005a11c5 mov dword ptr [ebp-4],10000h
    ctx.memory
        .write::<u32>(ctx.cpu.regs.ebp.wrapping_add(0xfffffffcu32), 0x10000u32);
    // mov dword ptr [ebp-0Ch],0 — the init the original is missing.
    ctx.memory
        .write::<u32>(ctx.cpu.regs.ebp.wrapping_add(0xfffffff4u32), 0x0u32);
    // Queue select. sel>5 (the `ja` at 0x5a11cc) reinterprets the node arg as
    // the queue; sel 1..=5 picks the embedded scheduler's queue at
    // +[4,0x20,0x3c,0x58,0x74]. Both continue into the shared body 0x5a11f1.
    let above = !ctx.cpu.flags.contains(Flags::CF) && !ctx.cpu.flags.contains(Flags::ZF);
    ctx.cpu.regs.edi = if above {
        ctx.memory
            .read::<u32>(ctx.cpu.regs.ebp.wrapping_add(0xcu32))
    } else {
        const QUEUE_OFS: [u32; 5] = [0x4, 0x20, 0x3c, 0x58, 0x74];
        ctx.cpu
            .regs
            .esi
            .wrapping_add(QUEUE_OFS[ctx.cpu.regs.eax as usize])
    };
    ctx.indirect32(0x5a11f1)
}
