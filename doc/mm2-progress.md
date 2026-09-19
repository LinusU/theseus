# Midtown Madness 2 progress

Handoff log for the MM2 agent loop. Read this whole file at the start of
every milestone; it is kept short on purpose. The complete history through
2026-09-08 (about 1,200 entries) lives in `doc/mm2-progress-archive.md`:
grep it for a symbol, file, or API name to learn whether something was
already tried, and never read it end to end.

## Status board

State: `game/Midtown2.exe` translates (99,353 blocks, 93.8% code coverage),
builds with `cargo build --profile fast -p mm2`, and reaches the menus,
lobby, London and San Francisco races headless and windowed. Current runs
produce no `out/mm2/missing.txt`.

User-requested priority backlog, in order. Open items outrank every audit:

1. Single-click input: DONE. Root cause was macOS never activating the
   process plus a leaked first window; user-confirmed 2026-09-08.
2. Arrow-key driving: DONE, same fix, user-confirmed 2026-09-08.
3. Missing UI text: DONE 2026-09-12. `DrawTextA` now rasterizes the
   built-in bitmap font into the DC's bitmap (shared core with
   `TextOutA`); a headless frame shows the driver-info panel text
   ("RANKING: AMATEUR", "LAST RACE: LONDON'S CALLING", ...).
4. In-race graphical glitches: DONE 2026-09-18 (live display capture
   under real delivered input). `FOGENABLE` gating fixed the
   washed-out screen. A 2026-09-08 frame survey of the scripted London
   crash-course race found no non-content defect: the dominant artifact
   (a large grey rectangle once the car leaves the course) is a correctly
   alpha-blended translucent modal veil — probe: untextured TRIANGLEFAN,
   RHW verts (128,48)-(512,432), diffuse 0x80101f5d, SRCALPHA/INVSRCALPHA —
   whose panel contents are the known missing `nodeGetBitmap` assets.
   Correction 2026-09-14: the "empty city" some runs showed was not LOD
   content — it was a degenerate draw-distance value persisted in the
   test profile (see the 2026-09-14 entry); the renderer draws the full
   city under a default profile. 2026-09-15: a healthy gfxconf selects
   the HWTNL device, under which the game submits untransformed
   geometry — the rasterizer now runs those verts through the device
   WORLD*VIEW*PROJ+viewport path, so the in-race world also draws on
   the hardware device (texture-stage MODULATE honored, WRAP/MIRROR/
   CLAMP addressing, Bayer dither). 2026-09-15: artifact hunt resolved —
   a controlled A/B under stale and healthy gfxconf records produced the
   identical scene; the "black mass" and oversized glow are authentic
   translucent particle/flare sprites at a camera wedged on a wall, and
   the race HUD (CHECK counter, timer, checkpoint arrow) renders under
   the transform path in blitz. Untransformed draws are now clipped at
   the near plane like real D3D, and a latched `drew_since_clear` flag
   that skipped every color Clear in-race is fixed — the frame-start
   clear now lands, so the sky renders sky-grey instead of black.
   DONE 2026-09-18: live display capture while real CGEvent input drove
   the car (see the log entry) — menus, London crash-course, HUD, and
   the TIME'S UP modal all render correctly; the only candidate artifact
   (distant-facade moire) traced to `mips=0` draws, the game's own
   texture state, not an emulation gap. Activation, focus, clicks, and
   physical key delivery are all verified on real hardware since
   2026-09-17 (AX trust granted to the host).
5. Sound: DONE 2026-09-09. The banks were always in `mm2aud.ar`; the game
   never opened DirectSound because enumeration listed only the NULL-GUID
   primary driver. UI clicks now produce audio (mixer WAV peaks at the
   click times). Three `aud\aud22` names are genuinely absent from the
   archive (the game asks for them by literal name): `UIreplay.22k`,
   `impacts\caroncobble.22k` (shipped under `surfaces\`), and
   `surfaces\skidflagstone.22k` (shipped as `skidflagstone1.22k`) —
   authentic content quirks, not translation gaps. Music: DONE
   2026-09-14 — in-race `PlaySegment`+`MedTraffic` playback confirmed by
   mixer WAV and dmusic debug log; the game's notification thread frees
   every PMSG unread, so the notification stubs are complete for MM2.
6. Window resolutions and fullscreen: DONE, live-verified 2026-09-08.
   Resize to 1024x707, Alt+Enter into 1440x900 and back, and
   `THESEUS_FULLSCREEN=1` at launch all hold; a real click at the window
   centre maps to guest (320, 240) in every state.
7. Draw distance and LOD: SURVEYED. Zero unhandled render states. The
   "empty city" was stale profile data, not a renderer defect — the
   install's own `player1.cfg` (Linus) stores farclip 15.625 and
   `player2.cfg` (test) stores 7.8125, both below the 100–1000 UI range;
   the record round-trips `0x6B0970` raw, so these profiles render the
   void on retail too. Remaining warnings are missing LOD/bitmap
   content that ships absent from the archives (logged, harmless).

Shared-code audits (pointer validation, arithmetic, QueryInterface,
`Ptr::write` sweeps, `runtime::ops`, `tc` gather/codegen, `dos`) were
completed on 2026-09-07. Do not repeat them. Revisit a file only when a
reproduced failure points at it.

Before calling anything "missing content", grep the archive directories
(`head -c 4000000 game/mm2aud.ar | strings | grep -i <name>`); the retail
install is complete, and every such claim so far has been a Theseus gap.

Suspects worth a look when the backlog is otherwise blocked:

- DONE 2026-09-08: `IDirectDraw7::Release` and
  `SetCooperativeLevel(null)` — the object is refcounted and a null hwnd
  unbinds the window.
- Pedestrians: VERIFIED 2026-09-15. Root cause was the stale
  `gfxconf.dat` device record (see archive); regenerating it on a
  scratch install (`+0x50`=3, `+0x54`=2) clears all three AIMAP ped
  gates — a probe of the spawn path (`[ebx+84h]` count, gated by
  `[obj+64h]`, `[ebx+0A8h]`==3, `0x6820B4`) read `count=40` on a
  max-density SF roam, `AIMAP.Init: Done!` completed, and the game
  ran in-race with no crash (the 1 MiB guest-stack fix covers the
  ped mesh parser's 176 KiB `__chkstk`). DONE 2026-09-15: walkers
  visible on the promenade in dumped frames — see the
  D3DTS_WORLD=1 milestone below.
- DONE 2026-09-14: `cargo test -p winapi` was flaky in parallel —
  shared RefCell/global state (process heap, PLAYING, COM object
  blocks) made ~4-12 tests fail nondeterministically.
  `.cargo/config.toml` now defaults `RUST_TEST_THREADS=1`, matching
  `check.sh`'s existing serialization; `--test-threads=N` overrides.

## Rules for a milestone

- A milestone changes code or a test, or records a reproduced failure with
  the exact command. "Session baseline", "close-out", and "verification
  sweep" entries are not milestones and must not be committed on their own.
- Run `.devin/check.sh` before every commit and paste its last line into
  the entry. It formats, lints, tests, and builds only what changed.
- Claims about physical input, focus, fullscreen, or window size need
  `out/mm2/probe-input.sh` output from a machine with a display (see
  `AGENTS.md`). Without a display, leave the item open and say so.
- Keep an entry to the template below, about six lines. Long entries are
  what made the archive unreadable.
- Never touch `game/`, generated output, `missing.txt`, or reports.

## Entry template

```text
- YYYY-MM-DD <title>: What: <one sentence>. Repro: `<command>` -> <result>.
  Change: <files>. Check: <last line of .devin/check.sh>. Next: <blocker>.
```

## Environment notes

- macOS has no `timeout`; use `out/mm2/probe-input.sh N` for windowed runs
  or `( cmd & pid=$!; sleep N; kill $pid )` for headless ones.
- `cargo fmt --all` fails because `out/winpin/src/generated.rs` is absent;
  format with `rustfmt --edition 2024 <files>` (`check.sh` does this).
- Workspace-wide test and clippy runs must exclude `winpin`,
  `win32-extract`, and `sbaitso-sbtalker`.
- Headless smoke: `RUST_LOG=warn THESEUS_HEADLESS=1
  THESEUS_MISSING_ADDRS=out/mm2/missing.txt ./target/fast/mm2 game` for
  25 s; success is `test profile loaded` in the log and no `missing.txt`.
- Scripted London Blitz race (150 s): the injection line in `doc/mm2.md`
  under "macOS run/debug workflow".
- Live input and focus: `out/mm2/probe-input.sh 40`, then click and press
  arrow keys; success is `frontmost=mm2` at every sample and `WM_KEYDOWN`
  in the summary.
- Driving the window without a human (needs Accessibility permission for
  the app running the commands): keys via `osascript -e 'tell application
  "System Events" to key code 125'`, real clicks via `out/mm2/probe-click.swift`
  (see its header), resize via `set size of window 1 to {1024, 768}` in the
  same System Events `tell process "mm2"` form. Read the mapped guest
  coordinates back from the `wm` trace's `WM_LBUTTONDOWN` lParam. With no AX
  trust every synthesis path is dead: `osascript` errors "not allowed", and
  `CGEvent` posts (`cghidEventTap` and `postToPid`, clicks and keys) are
  silently dropped (verified 2026-09-14: `frontmost=mm2` throughout, the
  activation sequence delivered, zero input messages).

## Log (newest last; move entries older than about 20 into the archive)

- 2026-09-18 `GuestMem` block-local memory view kills the reloads:
  What: every generated block now opens with `let __mem =
  GuestMem::of(&ctx.memory)` and all ~75k `ctx.memory.read/write`
  sites route through it. `GuestMem` is a Copy snapshot of
  base/len/null_page/watch/watch_val as plain SSA values, so guest
  stores — which LLVM must assume can alias `ctx`'s fields — no
  longer force `bytes`/`len`/`null_page` reloads at every access.
  Disasm: the two `ldr` field reloads per access are gone; base/len
  sit in callee-saved regs (x22/x23) for the whole block. Repro:
  idle-menu flip rate on identical content (`RUST_LOG=warn
  THESEUS_HEADLESS=1 THESEUS_RPL_PROBE=1`, no injects) — new
  4440-4880/s vs old 4000-4400/s across the t=3-42s window
  (**~+8-10% guest throughput**). RPL-total A/B is unusable here:
  faster menus shift which screen fixed-wall-time injects land on,
  so totals mix phases. Gotcha: an intermediate build left
  `GuestMem` out of `runtime::*`'s re-exports and rustc's
  unresolved-name suggestion search turned name resolution into a
  >50min stall — exporting it restored ~4min builds. Change:
  `runtime/src/{memory,lib}.rs`,
  `tc/src/codegen/{mod,control_flow,misc,fpu}.rs`. Check:
  `check.sh: OK (fmt 6 files, clippy+test runtime tc, translate,
  build mm2, whitespace)`. Next: reg-field reloads after guest
  stores (same aliasing problem, would need hoisted regs),
  `indirect` slot hashing, cpu_loop on ret edges.
- 2026-09-18 BlockCache: dead low bits + 2048 slots: What:
  `slot()` hashed `addr & (SIZE-1)`, but code addresses are
  >=4-aligned so the low two bits were always zero — a quarter of
  the table never used. Now `(addr>>2) & (SIZE-1)`; SIZE 1024->2048
  since ~935 distinct indirect targets made the old table ~91% full
  (conflict misses dominate at that load). Repro: idle-menu flip
  rate 3900-4400/s vs 4440-4880/s — inside run noise (expected
  effect ~0.5% of indirect_slow's ~1%); kept on principle, not on
  measured delta. 282840 flips / 30s smoke clean. Change:
  `runtime/src/machine.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test runtime, build mm2, whitespace)`. Next: reg-field
  reloads after guest stores; `cpu_loop` trampoline on ret edges;
  `dispatch_job` per-draw channel cost.
- 2026-09-18 injected input verified delivered but menus ignore it
  (reproduced failure): What: the canonical scripted-race line
  (`THESEUS_INJECT_VKEY=0x0d,0x0d,0x28,0x28,0x28,0x28,0x0d` + clicks
  `540,450;530,440`) no longer navigates — the game stays on the main
  menu; clicks on RACES/QUICK RACE/QUIT-OK and Enter/arrows/Tab are all
  inert, while Escape still opens the QUIT? dialog. Verified the whole
  delivery path end-to-end: WM_KEYDOWN/MOUSEMOVE/LBUTTON*/CHAR enqueue at
  hwnd=1, pop via the game's pump, and dispatch through `call32_x86` to
  the real `gfxWindow` wndproc at 0x4a88e0 (a known block; no missing
  addrs); `GetCursorPos` reports the injected position (the game's own
  cursor sprite renders at it) and DI button/axis state updates. Two
  classes register (`DetectWindow` 0xfafbfc81, then `gfxWindow`
  0x4a88e0) and the last one wins — matching the real window, so
  dispatch is correct. Conclusion: input reaches the game; the menu is
  not acting on it — game-side state (likely a modal/focus state such as
  the driver combo, or an input-gate the prior runs didn't hit), not a
  delivery regression. This blocks scripted in-race benchmarks until
  resolved. Repro: `RUST_LOG=warn THESEUS_HEADLESS=1 THESEUS_FRAME_DUMP=
  /tmp/x.ppm THESEUS_INJECT_VKEY="0x0d@8000,0x28@8600" timeout 14
  ./target/fast/mm2 game` — frame still shows the main menu. Check:
  `check.sh: OK (fmt 0 files, whitespace)` (instrumentation reverted
  before the run). Next: find what gates the menu's input acceptance
  (watch a guest "menu-mode" flag, or compare against a last-good
  commit), and whether the popup's destroyed-window input state leaks.
- 2026-09-18 flip path: cache debug env knobs once: What:
  `Surface::flip` (plus `flush_raster_at` and `defer_flip_copy`)
  called `std::env::var` ~9x per flip for THESEUS_PED_PROBE/RIDE/
  RPL_PROBE/RPL_PLAY/RPL_EVENT/FLIP_DUMP(+AT)/STAGE_DUMP(+AT)/
  FLUSH_STATS — each `env::var` allocates a String and linearly
  scans environ, so ~4400 flips/s meant ~40k scan+alloc per second
  (getenv/env::var showed up ~0.4% in a menu-phase `sample`).
  Now read once: `FLIP_KNOBS` LazyLock in ddraw.rs and
  `ENV_KNOBS.flush_stats` in d3d7.rs. RPL_PROBE still emits lines;
  knob semantics unchanged (unparseable values stay inert). Repro:
  idle-menu flip rate ~4400/s — within noise of the pre-change
  build; kept as pure subtraction of wasted work. Change:
  `win32/winapi/src/ddraw/{ddraw,d3d7}.rs`. Check: `check.sh: OK
  (fmt 2 files, clippy+test winapi, build mm2, whitespace)`.
  Next: reg-field reloads after guest stores; cpu_loop trampoline
  on ret edges; dispatch_job channel cost.
- 2026-09-18 memory: cold self-less diagnostics unblock field caching:
  What: `null_ptr`/`read_oob`/`write_oob` took `&self`/`&mut self`, so
  the opaque calls could (in LLVM's view) write the `bytes`/`len`
  fields — forcing a reload pair after every generated memory access.
  They now take only `addr` (`u32`), are `#[cold]` so the call moves
  out of the hot path entirely, and the hot sequence shortens by the
  inline call setup. `Memory::null_ptr` is still called from
  `ptr.rs`/`thread.rs` as an associated fn. Note: `bytes`/`len` reloads
  persist anyway — LLVM can't prove a guest write through `bytes[x]`
  can't alias the fields inside ctx — but the call no longer sits
  inline. Repro: London roam 90s x2 -> RPL 238440/224520 vs prior
  ~221480 mean. Change: `runtime/src/memory.rs`, two winapi callers.
  Check: `check.sh: OK (fmt 3 files, clippy+test runtime winapi, build
  mm2, whitespace)`; 275 tests pass. Next: guest tail ~70% — remaining
  levers are codegen-level (per-access field caching is aliasing-
  blocked).
- 2026-09-18 backpressure steal + PD_VECS local stash: What: (a) when
  the draw pipeline sits >=PENDING_CAP behind, the emulation thread
  pops a batch of <=8 unexpanded jobs off EXPAND_Q and posts them to
  READY itself — the stall does expansion work instead of pure
  yield_now; submission order is unchanged (READY reorders by seq).
  (b) the per-draw PD_VECS global lock (a ~3% mutex-wait line) became
  a thread-local stash bulk-refilled ~1/9 as often. Repro: London roam
  90s x3 interleaved -> RPL mean steal 221480 vs THESEUS_NO_STEAL
  216600 (+2.2%); in-race sample shows swtch_pri yield ~4.9% -> ~3%.
  Change: `win32/winapi/src/ddraw/d3d7.rs` (`expand_pd`/`expand_and_post`
  split, `PD_STASH`, `THESEUS_NO_STEAL` diag knob). Check: `check.sh:
  OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`; 275
  tests pass. Next: guest tail still ~70% of main; rasterize's
  dispatch_job channel + verts_raw snapshot copy remain on the submit
  side.
- 2026-09-18 busy stage ring: skip enqueue, never drain: What: a busy
  `frame % 6` stage at flip used to force a synchronous
  `flush_raster_at` — ~150 drains/s in the menus at ~2-4ms each — and
  its `defer_mark` stale-marked the in-flight copies, feeding take
  misses. Now the enqueue scans for any free slot and a fully-busy
  ring just skips the copy (`defer_take` still presents the newest
  completed stage); QUEUE_CAP/PENDING_CAP bound the guest's lead, so
  the drain was never load-bearing. Repro: London roam 120s ->
  `flip: calls` 6669 -> 0 (drain wall 18.5s -> 0), RPL total
  148440 -> 240120 (+62%; menu phase 137760 -> 229800, in-race flat
  ~10680 -> 10320); presents ~256/s and dumped staged frames are
  complete/untorn (menus + in-race London). Change:
  `win32/winapi/src/ddraw/d3d7.rs`, `ddraw.rs`. Check: `check.sh: OK
  (fmt 2 files, clippy+test winapi, build mm2, whitespace)`; 275
  tests pass. Next: guest call32_x86 remains the main-thread
  majority.

- 2026-09-18 enqueue-path trims: index slice, dedup max scan, scalar
  mat_mul: What: (a) the index stream did a checked `Memory::read<u16>`
  per index even though `guest_range` already proved it in-bounds — now
  one slice fetch + `chunks_exact` parse. (b) `verts.iter().max()` ran
  twice (vert_bytes bound and vertex count) — computed once. (c)
  `mat_mul`'s `(0..4).map().sum()` fold (~150 main-thread samples) is
  written as four explicit fma terms with the same left-assoc order.
  Repro: same London roam command -> in-race ~92 flips/s vs ~86-88
  before; in-race frame dump identical (UNDERGROUND STATION street,
  cab, minimap). Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: guest call32_x86 (~60-70%) dominates; TriSetup
  pool reallocs (cap 64 vs ~200+ in-flight draws) and clip_poly_near /
  tri_verts vertex copies remain on the API side.
- 2026-09-18 lit-vertex invariants hoisted + spin-loop poll retune:
  What: (a) `build_lighting` now normalizes each light's view-space
  direction once per draw (the directional case — MM2's only kind —
  becomes a bare negation), derives spot cone cosines at parse, and
  flags `spec_dead` lights whose specular product with the material
  is all-zero; `lit_vertex` skips the half-vector+powf block for
  those, collapses power==0 to ndh=1 without touching `h`, and runs
  exact multiplies for powers 1/2 (only pow=0.4 keeps libm `powf`).
  (b) The worker idle-spin read `Instant::elapsed` every iteration
  (~2900 time-fn leaf samples/8s across threads); `elapsed` now polls
  every 1024th iter and the 32-class `has_claimable` scan every
  128th. An earlier variant polling the scan every 32nd on the
  cheaper loop tripled its rate and cost ~30% in-race via
  cls_done/cls_owner contention — cadence preserved instead.
  Repro: `RUST_LOG=warn THESEUS_HEADLESS=1 THESEUS_RPL_PROBE=1
  THESEUS_INJECT_VKEY="0x28@15000,0x0d@17500"
  THESEUS_INJECT_CLICK="62,73@25000;535,447@43000;530,440@45000"
  ./target/fast/mm2 /tmp/mm2g` -> in-race 86-88 flips/s vs 84
  baseline; lit in-race frame clean (cab taillights, UNDERGROUND
  STATION, minimap); light_vertex/powf/clock leaves gone from the
  top-40 sample. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: guest call32_x86 (~60-70%) dominates; host
  side is `rasterize` vertex fetch (VRec reads, mat_mul folds),
  TriSetup pool reallocs, clip_poly_near.
- 2026-09-18 per-tri setup hoisted to enqueue (`TriSetup`):
  What: the worker profile showed `FastSpan` (the NEON span kernel) at
  only ~5% of `render_band` — ~94% of raster time was the per-tri setup
  (edge functions, bound arrays, uv grads, mip pick) plus the per-row
  span solve, and that setup ran once per *claimed residue class* —
  every tri covering rows in N classes paid the same ~80-line math
  block N times. `DrawCmd.tri_verts` is now `tris: Vec<TriSetup>`:
  the whole class-invariant derivation (row/col range, area+cull,
  edge constants, blo/bhi/flat bound tables, uv_grad, const_w,
  uniform_w, tri_tex mip pick, rho_aff, attribute gradients, diffuse
  channel tuples) runs once at enqueue inside `tri_setup`, which
  returns `None` for degenerate/culled tris so they are never stored.
  `render_band_sel` just binds `tri.*` fields. The texture-matrix
  pass had to move *before* setup (it rewrites u/v that feed the
  gradients). Repro: London roam -> in-race 86.2 -> 91.4 flips/s.
  In-race frame verified (London street, UNDERGROUND STATION, black
  cab, opponent car, minimap). `raster_pool_drains_queued_draws_
  bit_for_bit` and `simd_span_kernel_matches_scalar` still pass.
  Change: `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK
  (fmt 1 files, clippy+test winapi, build mm2, whitespace)`. Next:
  guest `call32_x86` (~60% of main) and the per-row span solve +
  scalar spans for non-fast-path draws.
- 2026-09-18 chained block dispatch (`Tail` + `CPU::hops`): What:
  generated blocks now tail-call statically-known continuation targets
  directly (`return x5810b0(ctx);`) instead of returning `Cont(x…)` to
  the `cpu_loop` trampoline. LLVM sibling-calls the uniform
  `fn(&mut Context) -> Cont` signature (verified: `b` in disasm), so a
  direct edge costs ~5 instrs (hops ldrb/add/strb + tbz + b) vs ~11+
  for the trampoline round trip, and the callee keeps running on the
  same native frame. Every 256th chained edge still bounces through
  `Cont` (wrapping `u8` `CPU::hops`), bounding native-stack depth to
  256 frames if a backend ever misses the tail call. Runtime-computed
  edges (indirect/ret/callf) are unchanged `Cont` returns; near calls
  emit `ctx.push32/16(ret)` + chained tail, so the `call32/16` helper
  is bypassed. New: `codegen::Tail` (Fn vs Cont), `resolve_tail`,
  `emit_tail`, `emit_branch`; jcc/loop conditions are now inlined
  flag/counter expressions instead of `ctx.je(...)`-style helper
  calls (two-arm Cont construction gone). Repro (London roam, 160s
  wall): 52680 -> 52920 flips (+0.5%, inside run noise; the parked-car
  scene is fill-bound). `sample` of the new binary confirms dispatch
  is off the leaf profile; remaining guest leaves are out-of-line
  `Memory::read/write`, `push32/pop32`, `FPU::*`, `Int::bits/
  low_byte` calls. 52k flips exercised menus+race with no panic or
  unknown-addr. Change: `runtime/src/machine.rs`,
  `tc/src/codegen/{mod,control_flow}.rs`. Check: `check.sh: OK (fmt
  7 files, clippy+test runtime tc, translate, build mm2, whitespace)`.
  Next: `#[inline]`/const for the `Int` helpers, `Memory::read/write`
  fast path, `push32/pop32`, `FPU::*` — the out-of-line leaf calls.
- 2026-09-18 `Int::BITS` const + inlined `Int` leaf helpers: What:
  generated flag ops (`sub`/`add`/`and`/`or`/`xor`/`neg`/`sbb`,
  shifts, `bt*`, `mul`, `bsr`) monomorphize into the mm2 crate, but
  their inner `Int::bits()`/`low_byte()` calls hit concrete `u8/u16/
  u32/u64` impls in the runtime crate — out-of-line `bl`s, ~2 per
  flag-writing instruction. `bits()` is now the associated const
  `Int::BITS` (resolved at monomorphization — `x >> (BITS-1)`
  compiles to `lsr #31`), and `low_byte`/`high_bit` are `#[inline]`.
  `nm` on the new binary shows zero `Int::bits`/`low_byte` symbols;
  a `cmp`+`jcc` block shrank ~40% and its flag math is now pure
  `eor`/`lsr`/`csel` chains. Repro (London roam, 160s wall, RPL
  split at `GAMETYPE: roam`): baseline 52680 total (race phase
  9960) -> 53760 total (race 10680, +7.2% in-race vs baseline).
  Change: `runtime/src/ops/{int,bit,math,shift}.rs`. Check:
  `check.sh: OK (fmt 11 files, clippy+test runtime, build mm2,
  whitespace)` (same gate run as the following entry; the two were
  verified together).
- 2026-09-18 `#[inline]` the guest leaf ops (regs/memory/stack/FPU/
  ret/indirect): What: every generated micro-op was an out-of-line
  `bl` — ~137k `push/pop` sites, ~74k `memory.read/write` sites, ~29k
  `regs.get_*/set_*` sites, ~174k `fpu.get/set/push/pop` sites, ~12.7k
  `ret32`, ~3.8k `indirect32` — each paying call+ret+location-arg
  setup for bodies of a few instructions. Now `Regs` accessors,
  `Memory::{check_access,try_read,read,try_write,write,index,
  index_mut}`, `Context::{push32,push16,pop32,pop16,indirect*,
  ret32,ret16}`, `segofs*`, `FPU::{get,set,push,pop,st0,st_offset,
  inc_top,dec_top,ffree,ffreep,swap,status,compare,compare_flags,
  set_cmp}`, and `BlockCache` ops are `#[inline]`; the OOB/log/miss
  paths moved to `#[cold] #[inline(never)]` splits (`read_oob`,
  `write_oob`, `index_*_oob`, `watch_log`, `indirect_slow`) so
  inlined bodies stay tight — a `mov reg,[mem]` is now ~9 instrs
  (null-page cmp, bounds cmp, `ldr`) instead of `bl` + callee.
  Disasm-verified. fast-profile build went 2m24s -> ~3m30s.
  Repro (London roam, 160s wall, RPL split at `GAMETYPE: roam`):
  baseline 52680 total / 9960 race-phase -> 55200 / 11160
  (**+12.0% in-race**, +3.1% menu-phase); 55k flips ran clean.
  Change: `runtime/src/{registers,memory,machine,lib,fpu}.rs`,
  `runtime/src/ops/{misc,control_flow}.rs`. Check: `check.sh: OK
  (fmt 11 files, clippy+test runtime, build mm2, whitespace)`.
  Next: re-sample the guest thread — likely `call32_x86`/`cpu_loop`
  Cont dispatch on dynamic edges, `ops::string`/`ops::fpu` concrete
  helpers, and `fpu.set_cmp`-adjacent status work remain.
- 2026-09-18 Per-flag liveness: emit only the flags a later read may see:
  What: dead-flag elision was all-or-nothing per instruction — a
  `cmp`/`test`/`add` feeding a single `jne` still paid the full
  six-flag computation (~25 instrs incl. the PF eor-fold). The marks
  are now per-instr live-write masks (`w & live`); `add`/`sub`/`and`/
  `or`/`xor`/`inc`/`dec`/`neg`/`cmp`/`test` with partial liveness emit
  `let res = <wrapping op>;` plus only the live `flags.set(F, ...)`
  lines, using formulas verified against the runtime helpers
  (CF:`res<x`/`x<y`; AF:`(x^y^res)&0x10`; OF sign-bit xor pairs;
  logic ops clear CF/OF; neg/inc/dec edge formulas). Flag readers
  (sbb/adc/shifts/rotates/mul/bt*) keep the full helpers — their
  writes stay a correct superset. Generated `cmp`+`jne` is now
  `cmp;csel;orr;str` (~7 instrs), disasm-verified. Repro (London roam,
  160s wall, RPL split at `GAMETYPE: roam`): baseline 52680/9960 ->
  56280/11520 (**+15.7% in-race** cumulative over M1-M4, +3.2% this
  step; menu +4.7%). 169 tc tests incl. new partial-mask assertions;
  56k flips clean. New generated-code lint noise: `x < 0x0` const
  compares from `cmp r,0` CF sets (harmless). Change:
  `tc/src/codegen/{mod,math,misc}.rs`. Check: `check.sh: OK (fmt 3
  files, clippy+test tc, translate, build mm2, whitespace)`. Next:
  main thread is ~60% inlined guest blocks + ~28% raster help; sample
  again for the next lever.
- 2026-09-18 Tail-chain dynamic `indirect` jmp/call edges: What:
  `Tail::Dyn` — a runtime-resolved `ctx.indirect*` continuation is now
  tail-called in place (`let cont = ...; if hops==0 { return cont }
  return (cont.0)(ctx)`), removing the cpu_loop trampoline round-trip
  for vtable calls and jump tables (~4k sites). `ret`-family tails
  still return `Cont` to the trampoline on purpose: their resolved
  target can be the `RETURN_FROM_X86` sentinel, which `cpu_loop` must
  observe *without* invoking (chaining it would run
  `return_from_x86` on every host->guest call completion). The
  now-dead `Tail::Cont` variant was removed; `into_cont` still serves
  `callf`'s argument position. Repro: London roam 160s wall —
  56160 flips total / 11400 in-race, flat vs M4 within noise (rets
  dominate dynamic edges and still bounce); strictly less work per
  dynamic edge. Check: `check.sh: OK (fmt 2 files, clippy+test tc,
  translate, build mm2, whitespace)`. Next: the remaining guest cost
  is plain-block work + the `cpu_loop` iteration on ret edges; a
  guest-instr-level profile needs a counter, not samples.
  Addendum: also tried chaining near `ret` tails (pop32+bump inline,
  sentinel-guard on the popped *address* rather than the resolved fn —
  fn-pointer compare is ICF-fragile and spams
  unpredictable_function_pointer_comparisons at 12.7k sites). Measured
  55440/11160 — flat-to-worse vs M5, so reverted; `ret` stays a
  `Cont`-return and the sentinel path is documented in the Ret arm.
- 2026-09-18 Bigger indirect-target cache + profiled the new hot spots:
  What: `BlockCache::SIZE` 64 -> 1024 (direct-mapped probe stays ~3
  instrs; 16KB per Context). A race-phase `sample` showed
  `indirect_slow` at ~1.3% and, more importantly, the post-M5 split:
  ~43% of the main thread inside `IDirect3DDevice7::Clear` -> the
  deferred raster flush (`render_band_sel`/`FastSpan::run`), ~15% in
  `DrawIndexedPrimitive*` submission, ~2% `Flip`, and the guest itself
  is now a flat long tail (top block fn ~0.8%, hundreds under 0.1%).
  Repro (London roam 160s): 56640 flips total / 11640 in-race — best
  so far; cumulative vs the 52680/9960 baseline is **+7.5% total,
  +16.9% in-race**. Check: `check.sh: OK (fmt 1 files, clippy+test
  runtime, build mm2, whitespace)`. Next: the raster path is the
  remaining bulk — `render_band_sel`/`FastSpan::run` span work and
  `rasterize`'s per-draw HashMap state lookups; guest-side wins left
  are mostly register-locals-per-block, which is a big redesign.
- 2026-09-18 blit slice writes + single-copy composite: What: a fresh
  roam `sample` put ~76% of the main thread in `BltFast -> blit_copy`
  (the game fires ~25k color-keyed sprite blits/s for HUD+minimap tiles).
  The keyed/stretched/convert paths now write through one dst row slice
  instead of a per-pixel `Memory::write_bytes`, the stretch paths step
  `sx` by Bresenham carry instead of a divide per pixel, contiguous
  same-format blits take a single `copy_within`, and `THESEUS_SRC_DUMP*`
  reads moved to `ENV_KNOBS`. Repro: London roam 90 s -> 54120 flips vs
  45480 baseline (+19%); frame dump verified intact. Change:
  `win32/winapi/src/ddraw/ddraw.rs`, `d3d7.rs`. Check: `check.sh: OK
  (fmt 2 files, clippy+test winapi, build mm2, whitespace)`. Next:
  re-sample — expect raster drain or guest tail to dominate now.
- 2026-09-18 cached RastTargets + queue-claim race fix: What: the
  post-blit profile put the deferred raster drain on top, and
  `rasterize` was rebuilding the whole `RastTargets` snapshot (~24
  map probes + surface borrows + mip walk + lighting) for every draw.
  Draws now share a per-device snapshot cache keyed by
  (bound stage-0 texture, render target) — MM2 rebinds textures per
  draw (~33k/s), so a bare epoch key thrashed (~47% miss); rebinds
  move the key instead of invalidating. A global `RAST_EPOCH` still
  guards every draw-visible input (render/TSS/transforms/viewport/
  material/lights/surface structure + pixel alloc). Also fixed a
  pre-existing deferred-queue crash (`index out of bounds` on a
  recycled `DrawCmd`, seen in mm2-m5b-era logs and twice this run):
  `cls_done` now packs `(batch_epoch<<32)|cursor` and claims CAS, and
  flush reset order is qlen->epoch->cursors so a claimant straddling
  a reset can never read recycled slots. Repro: London roam 90 s ->
  55440 flips vs 54120 (+2.4%); 3 consecutive clean runs past the
  old ~50k-flip crash point (was ~50% crashy); menu+vehicle-select
  frame dumps intact. Change: `win32/winapi/src/ddraw/d3d7.rs`,
  `ddraw.rs`, `ddraw7.rs`. Check: `check.sh: OK (fmt 3 files,
  clippy+test winapi, build mm2, whitespace)`; 275 tests pass.
  Next: the drain is still the bulk — remaining submit cost is
  per-tri clip/setup/vertex reads; also worth profiling whether the
  keyed cache's per-key clones (`tex_mips` Vec) are worth pooling.
- 2026-09-18 empty-flush fast path + Arc mip chains: What: every
  Blt/Lock/Unlock/GetDC hazard check calls `flush_raster` (~20k/s),
  and an empty queue still paid for the claim-scan, condvar wait, and
  span clears — now it bails on `qlen == 0` right after
  `close_pending`. `RastTargets.tex_mips` is `Arc<[..]>` so a snapshot
  cache hit costs an atomic bump instead of a Vec alloc (MIP_POOL
  still feeds builds). Tried and rejected: CLAIM_RUN 8->4 (noise,
  slightly worse), PLAN_MOD 32->64 (~-11% — run_rows' NEON constant
  prologue is per (tri,class) call, doubling it starves the workers).
  Repro: London roam 90 s -> 58080 and 58920 flips vs 55440 (+5.7%);
  title/vehicle-select frame dumps intact, 0 panics. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`; 275 tests pass. Next:
  drain is still ~34% of the main thread — the class-owner tail
  imbalance is the remaining structural cost; per-tri
  clip/setup/light_vertex (~1.5%) is the next submit-side target.
- 2026-09-18 lock-free parked-worker notify: What: `push_cmd` took the
  `park` mutex + ran `has_claimable` (up to 64 atomic loads) on every
  enqueue; the parked count now lives in an atomic incremented under
  `park` before the worker's claimable recheck, so producers gate the
  notify on a lock-free `parked_n != 0` — `0` provably means nobody is
  waiting on a stale view (no lost wakeup). Rejected along the way:
  same-value skips in `set_render_state`/`set_tss` — the observable-
  value read does a hi-map probe that costs more than the Relaxed
  epoch store it saves (-11%). Repro: London roam 90 s -> 58320 flips
  (vs 55440 pre-M2 baseline ~ +5%); the parked-gate removes per-push
  lock traffic but is within run noise. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`; 275 tests pass.
  Also rejected after benchmarking: `claim_class` picking the
  most-remaining class instead of first-come (-26%: the two-pass scan
  plus CAS retry churn on the hot claim path swamps any tail win), and
  `run_rows` per-tri prologue hoisting — only ~9 of ~30 vector splats
  are tri-invariant, so moving the tri loop inside the kernel buys
  little for a big refactor. Next: the rasterizer is at its
  cheap-lever limit — kernel is NEON-clean (scalar_px=0), claims are
  CAS, submit is sliced. What remains is either deep (kernel
  specialization per (tex_fmt, blend) pairs, or register-locals in
  generated blocks) or structural (a second producer thread for
  translate-independent work).
- 2026-09-18 block-merge (superblock) experiment: REVERTED. What: tried
  tail-duplicating small unconditional successors (jmp/fallthrough/
  builtin-call/jcc-not-taken, caps 6/2/80) into the caller's emitted fn
  to remove the hops+tail dispatch on ~33% of static edges. The
  emission was correct (incl. a boundary flag-liveness fix so a jcc's
  taken arm keeps its flag needs) and covered edges dropped to a lone
  `b`, but London roam 95 s measured 46.9k-48.5k flips vs the 53.3k
  baseline — a consistent ~10% loss, plus ~6x translate-build time
  (+15.6% emitted source). The dispatch saving is real but smaller than
  the i-cache/branch-spread cost of duplicating multi-pred blocks.
  Repro: London roam 95 s, `RPL[46920]/[48000]/[48480]` vs baseline
  `RPL[53280]`. Change kept: `loop_cond`/`gen_instr_or_stub`
  extractions (emission-identical refactors) and a dos crate fix
  (stale `recent:` initializers that broke `cargo check -p dos`).
  Check: `check.sh: OK (fmt 3 files, clippy+test dos tc, translate,
  build mm2, whitespace)`; 169 tc tests pass. Next: guest dispatch
  stays ~43% of the
  main thread but merging isn't the lever — evaluate a return-address
  shadow stack for the 12.7k `ret32` sites, or go after the ~20%
  submit-side rasterize path instead.
- 2026-09-18 producer-thread draw expansion + integer blend: What:
  `rasterize` now snapshots the device state and the referenced
  vertex/index bytes into a `PendingDraw` at call time, then hands it to
  a `rast-producer` thread that runs the whole expansion (vertex fetch,
  clip, `tri_setup`, `DrawCmd` build); the emulation thread drains the
  completed commands into `submit_cmd` at every draw, and every queue
  observer (`flush_raster`, fills) waits on a seq/done barrier first so
  a still-expanding draw can't jump past it. `blend_565`'s two dominant
  MM2 modes (SRCALPHA/INVSRCALPHA, ONE/ONE) are integer math instead of
  per-channel f32 divides, scalar and NEON both; the generic f32 path
  covers the rest. Repro: London roam 90 s, same binary A/B —
  `RPL[50040]/[51600]/[49440]/[50160]/[51120]` (avg 50.5k) vs
  `THESEUS_NO_PRODUCER=1` `RPL[49200]/[51600]/[45960]` (avg 48.9k) —
  +3% within run noise, but a `sample` shows the Flip drain collapse
  from ~28% to ~9% of the main thread while band workers stay ~38%
  idle (game submits in bursts). Change:
  `win32/winapi/src/ddraw/d3d7.rs`, `runtime/src/memory.rs`
  (`Memory::from_bytes_slice` lets `VRec` read the snapshot).
  Check: `check.sh: OK (fmt 2 files, clippy+test runtime winapi, build
  mm2, whitespace)`; 275 winapi + 170 runtime tests pass. Next: the
  submit side still keeps the `t` snapshot + `verts_raw` copy +
  `drain_completed`/`submit_cmd`/`push_cmd` machinery on the emulation
  thread (~46% of it); the remaining lever is either pushing submit
  itself through the producer (ordering + `drew_since_clear` need care)
  or the guest-side ~43% dispatch cost.
- 2026-09-18 producer-thread draw expansion + integer blend: What:
  `rasterize` now snapshots the device state and the referenced
  vertex/index bytes into a `PendingDraw` at call time, then hands it to
  a `rast-producer` thread that runs the whole expansion (vertex fetch,
  clip, `tri_setup`, `DrawCmd` build); the emulation thread drains the
  completed commands into `submit_cmd` at every draw, and every queue
  observer (`flush_raster`, fills) waits on a seq/done barrier first so
  a still-expanding draw can't jump past it. `blend_565`'s two dominant
  MM2 modes (SRCALPHA/INVSRCALPHA, ONE/ONE) are integer math instead of
  per-channel f32 divides, scalar and NEON both; the generic f32 path
  covers the rest. Repro: London roam 90 s, same binary A/B —
  `RPL[50040]/[51600]/[49440]/[50160]/[51120]` (avg 50.5k) vs
  `THESEUS_NO_PRODUCER=1` `RPL[49200]/[51600]/[45960]` (avg 48.9k) —
  +3% within run noise, but a `sample` shows the Flip drain collapse
  from ~28% to ~9% of the main thread while band workers stay ~38%
  idle (game submits in bursts). Change:
  `win32/winapi/src/ddraw/d3d7.rs`, `runtime/src/memory.rs`
  (`Memory::from_bytes_slice` lets `VRec` read the snapshot).
  Check: `check.sh: OK (fmt 2 files, clippy+test runtime winapi, build
  mm2, whitespace)`; 275 winapi + 170 runtime tests pass. Next: the
  submit side still keeps the `t` snapshot + `verts_raw` copy +
  `drain_completed`/`submit_cmd`/`push_cmd` machinery on the emulation
  thread (~46% of it); the remaining lever is either pushing submit
  itself through the producer (ordering + `drew_since_clear` need care)
  or the guest-side ~43% dispatch cost.
- 2026-09-18 change-gated `RAST_EPOCH` bumps + boxed channel sends:
  What: `set_render_state`/`set_tss`/`SetTransform`/`MultiplyTransform`/
  `SetMaterial`/`SetLight`/`LightEnable` now bump the draw-snapshot epoch
  only when the value actually changes — MM2 rewrites the same render
  states every draw, and an unconditional bump rebuilt every cached
  `RastTargets` between them. `PendingDraw`/`DrawCmd` channel sends are
  boxed so each hand-off is a pointer, not a ~1.4 KB memcpy. Repro:
  London roam 90 s -> `RPL[52560]/[51960]/[52680]` (avg 52.4k) vs 50.5k
  pre-gating — +4%. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh` pending; 275 winapi tests pass. Next: submit machinery
  (`drain_completed`/`submit_cmd`/`push_cmd`/`bucket_tris`) is still on
  the emulation thread; the alternatives left are full-producer submit
  or the ~43% guest dispatch cost.
- 2026-09-18 Arc-shared draw snapshots: What: `targets_cache`,
  `PendingDraw.t`, and the producer channel now carry
  `Arc<RastTargets>` — a snapshot-cache hit is a refcount bump, and the
  ~1.4 KB struct clone happens inside `expand_draw` on the producer.
  `DrawCmd.t` deliberately stays inline: an Arc there cost ~40% (kernel
  prologue reads `t` fields per span — measured `RPL[31680/32040/
  31440]` before tracing it to a leftover benchmark process polluting
  the run; the inline form is still safer for the hot path). Repro:
  London roam 90 s -> `RPL[52320]/[52680]` ≈ the 52.4k pre-change band.
  Change: `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1
  files, clippy+test winapi, build mm2, whitespace)`; 275 tests pass.
  Next: the submit machinery (`submit_cmd`/`push_cmd`/`bucket_tris`)
  still runs on the emulation thread — the remaining raster lever is
  moving it onto the producer (ordering across the shared span lists
  and `drew_since_clear` needs care).
- 2026-09-18 Producer-side queue submission: What: the producer thread
  now owns the whole submit path — hazard checks, the pending-merge,
  `push_cmd`, and span registration — so the emulation thread's draw
  call is just snapshot + channel send; fills ride the same channel
  (`ProdJob::Cmd`) preserving submission order. Shared span lists and
  `drew_since_clear` moved to mutex-protected state; `SUBMIT_LOCK`
  pairs [register spans + append] on the push side with
  [verify-done + collect + clear] on the reclaim side so a producer
  push can never land in a collected slot or lose its spans; the
  pending draw flushes out the moment the job channel runs dry instead
  of waiting for a barrier round-trip, and `PENDING_ACTIVE` lets the
  barrier skip the round-trip when nothing is held. Repro: London roam
  90 s -> `RPL[52560]/[52800]/[52320]` ≈52.6k (vs ~52.4k) — neutral on
  RPL, but the emulation thread no longer does queue bookkeeping.
  no-producer A/B: `RPL[51840]`, no panics. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`; 275 tests pass. Next:
  main-thread remainder is guest code + flip drain; next lever is
  runtime dispatch (`call32_x86`/`ret32` shadow stack).
- 2026-09-18 flush fast path + pending-draw ordering: What:
  `flush_raster` now returns without `producer_barrier` when nothing is
  in flight (`PEND_DONE==PEND_SEQ`), the queue is empty, and no pending
  draw is held — the ~5.6k/s BltFast/Lock hazard flushes against an
  idle pipeline skip the barrier round-trip. Required ordering fix:
  `close_pending` now clears `PENDING_ACTIVE` only *after* `push_cmd`
  publishes (it previously cleared first — a reader could see
  `qlen==0 && !ACTIVE` mid-push). Ruled out by measurement this pass:
  NEON texel decode replacing the 1 MB `TEXEL_DECODE` LUT (microbench
  103.3 vs 102.7 ms/iter — the LUT stays cache-resident), QoS pin to
  performance cores (51k vs 52k — no E-core starvation), `ret32` shadow
  stack (`indirect` <1% of samples). Profiling note: `run_rows` is
  ~45% of all CPU and already lane-masked/chunk-early-out/raw-load
  optimized; main ≈ 60% guest + ~30% flip drain tail. Methodology fix:
  `VAR=x cmd &` puts a subshell PID in `$!` — `kill $!` orphans the
  real mm2; use `pkill -x mm2`. Strays at ~170% CPU each polluted
  several earlier benchmarks. Repro: London roam 90 s ->
  `RPL[52920]/[51120]/[51240]` ≈51.7k vs 52k clean baseline — neutral
  in-race (the queue is rarely empty mid-burst), but the fast path
  covers menu/idle phases and the ordering fix is a real correctness
  improvement. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`; 275 winapi tests pass. Next: the remaining
  ~30%-of-main flip drain tail needs deferred present (queue a
  stage-copy job, present one frame late) — real but a large, risky
  ring-reclaim redesign; alternatively accept the plateau.
- 2026-09-18 log rotation: What: the log had grown to 114 entries
  (1920 lines); the oldest 94 moved to `doc/mm2-progress-archive.md`
  in file order, leaving the newest 20 here. Note: a 09-18 block had
  been prepended newest-first above the 09-17 entries, so the moved
  span is not strictly chronological — the archive is grep-only.
  Repro: `wc -l` -> 561/5390 lines. Change: `doc/mm2-progress.md`,
  `doc/mm2-progress-archive.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: profile the
  current plateau (~51-52k flips/90s roam; main ~60% guest + ~30%
  flip drain tail) for the next lever.
- 2026-09-18 kill producer waits: `drew` flag call-time + drain-before-
  barrier: What: (a) `Clear` waited ~21% of the main thread on
  `producer_barrier` just to read `DREW_SINCE_CLEAR` — the flag moved to
  `Device::drew`, marked on the emulation thread at draw-accept time in
  `rasterize` and reset by `Clear`/`BeginScene` on the same thread, so
  no wait is needed. (b) `flush_raster` now drains the already-queued
  batch before calling `producer_barrier`, looping so the barrier's
  pushed tail drains too — the drain's locked re-verify already
  tolerated mid-drain pushes. Producer-side callers (`IS_PRODUCER`)
  drain once and return (a loop would spin on a `PEND_DONE` only the
  in-flight job can advance). Repro: London roam 90s -> in-race
  `sample` shows `Clear` ~0% (was 21%) and the flip's producer-tail
  `swtch_pri` 1154->168 samples (~17%->3%); in-race flips ~3120->~4800
  between comparable runs and one sampled run hit `RPL[51360]` in 83s.
  Change: `win32/winapi/src/ddraw/d3d7.rs` (`Device::drew` field;
  `DREW_SINCE_CLEAR`/`PendingDraw::this`/`DrawCmd::this` removed;
  `drain_queued` extracted). Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`; 275 tests pass. Next:
  main thread is now ~51% Flip (real drain ~28% + worker join ~17%)
  and ~8% draw-call submit; next lever is the drain tail's join wait
  or guest dispatch.
- 2026-09-18 CLAIM_RUN 8->2: What: the flip drain's join wait is
  bounded by the last claimed run — 8 cmds' residue-class slices left a
  ~17%-of-main tail; claiming 2 shrinks it (claim CAS/reload overhead
  stays trivial against ~µs-per-item raster work). A/B'd `CLAIM_RUN=1`
  too — same result as 2, so kept 2 (less churn). Repro: London roam
  95s -> `RPL[51840]`/`[52800]` with in-race ~5040/5760 flips vs
  ~4320-4800 at `CLAIM_RUN=8` post-overlap and ~3120 at the pre-change
  baseline. Change: `win32/winapi/src/ddraw/d3d7.rs` (one const).
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`; 275 tests pass. Next: join wait now ~10%-ish; main is
  ~half Flip drain — remaining levers are drain-tail work stealing or
  guest dispatch (`call32_x86` ~40%).
- 2026-09-18 drain spin before condvar sleep: What: under the
  drain-overlap loop a class can become claimable mid-drain with no
  `done` notify (producer pushes after a class owner released, or an
  early release) — the main claimant used to sleep until the final
  fold, missing it. Now it spins for ~8k iterations watching
  `items_done` (a fold landed) and `qlen` (a push landed), re-scanning
  claims on either, falling to the condvar wait only when the queue
  truly stalls. A post-change in-race sample shows `cond_wait` inside
  the flush collapsing 841->26 of ~5200 main samples (~15%->0.5%; the
  residue moved to a ~7% spin + ~36% real `run_rows` work). Repro:
  London roam 95s -> `RPL[46080]`
  (slow menu phase) and `RPL[64200]` (quiet machine), in-race
  ~5640/5880 vs ~5040/5760 — neutral-to-slightly-positive; kept for
  the correctness-of-opportunity fix it covers. Also measured and
  REVERTED this pass: `PENDING_CAP` 1024->4096 (neutral — bursts stay
  under 1024 anyway). Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`; 275 tests pass. Next: plateau ~52k total / ~5.5k
  in-race; remaining non-work main time is a structural join tail —
  next levers would be PLAN_MOD=64 (halve per-class tail, widens
  class_mask to u64) or deferred present (large ring-reclaim redesign).
- 2026-09-18 PLAN_MOD=64 measured, reverted: What: raised the
  residue-class count to halve the per-class drain tail — required
  `class_mask: u32->u64` and was measured slower: `THESEUS_FLUSH_PROF`
  in-race flush avg ~6.0ms at qlen~210 vs ~4.0ms at qlen~105 on 32
  classes, and ~8% fewer total flushes in the same 95s window. Doubled
  bucket/claim/kernel-prologue overhead per cmd outweighs the finer
  tail; same-class ordering can't be split anyway (cmds sharing rows
  must render in order). Also note: a `u64` mask with `PLAN_MOD=32` is
  WRONG — `rotate_left` wraps bits into classes ≥32 and panics
  `bucket_tris`; mask width must equal PLAN_MOD. Repro: London roam
  flushprof logs (`/tmp/mm2-fp64.log` vs `/tmp/mm2-fp32c.log`).
  Change: none kept (reverted). Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`; 275 tests pass on the
  reverted state. Next: the drain tail is now dominated by genuinely
  busy workers, not unclaimed work — remaining levers are deferred
  present (risky ring redesign) or accepting the ~52k plateau.
- 2026-09-18 live display drive + capture (item 4 closed): What: ran
  the windowed build on /tmp/mm2g and drove it with real CGEvent
  input (probe-key Return x2 -> CRASH COURSE, probe-click on GO
  DRIVE, probe-hold Up arrow) while capturing the window with
  `screencapture -l<winid>`. `frontmost=mm2` at every sample, the wm
  trace logged WM_KEYDOWN/WM_KEYUP and WM_LBUTTONDOWN/UP, and the
  captures show the cab driving through London (sidewalk, TIME'S UP,
  translucent end-of-lesson modal with readable menu text) — no new
  defect vs the headless frame survey. The only candidate artifact,
  a swirly moire on distant facades, traced via
  `THESEUS_PROBE=30,60,120,240` on a headless in-race run to draws
  binding `mips=0` textures — the game's own unmipped surfaces /
  MIPFILTER state, so point-sampled minification aliases the same on
  real D3D7 hardware. Repro: windowed `./target/fast/mm2 /tmp/mm2g`
  + CGEvent input + screencapture (scratch script
  /tmp/mm2-live-drive.sh). Change: doc only. Check: `check.sh: OK
  (fmt 0 files, whitespace)`. Next: perf plateau levers — deferred
  present or guest dispatch.
- 2026-09-18 push/pop real-mode cold-split: REVERTED. What: the
  race-phase `sample` still showed `Context::push32` outlined at ~157
  codegen-unit copies (~3.4% of main thread) — `#[inline]` alone was
  not enough for LLVM at the ~137k generated push/pop sites. Splitting
  the real-mode arm into `#[cold]` helpers dropped the binary to one
  cold symbol and zeroed its profile hits, but London roam 95s A/B
  measured RPL[62160]/[63120] vs clean-baseline RPL[63960]/[64200] —
  ~-2%, at best neutral. IMPORTANT methodology correction: the ~52k
  RPL figures in earlier entries were polluted by stray benchmark
  processes; on a clean machine the same-window baseline is ~64k.
  Repro: `RUST_LOG=warn THESEUS_HEADLESS=1 THESEUS_RPL_PROBE=1
  THESEUS_INJECT_VKEY="0x28@15000,0x0d@17500"
  THESEUS_INJECT_CLICK="62,73@25000;535,447@43000;530,440@45000"
  ./target/fast/mm2 /tmp/mm2g`, 95s wall. Change: none kept
  (`git stash drop`). Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: the outlined-leaf tail is now tiny; remaining
  levers stay deferred present or register-locals in generated blocks.
- 2026-09-18 deferred present via queued stage copy: What: `Flip` no
  longer drains the raster queue. It pushes a `CopyJob` command that
  snapshots the back buffer into a host `Stage` ring — each residue
  class copies only its own scanlines (`y≡slot`), so the queue's
  per-class order puts the copy after every earlier write to those
  rows and before every later one, tearing-free with no locking. The
  push bypasses the producer channel (`submit_fill` direct): a channel
  job would sit behind the ~600-job burst backlog and finish ~5 frames
  late; a direct push lands after the newest *queued* command and
  completes in ~1-2 frames, capturing a consistent draw-stream cut.
  `defer_take` uploads the newest completed stage; a miss presents
  NOTHING (no drain — a drain marks pending copies stale and forces
  every later flip to drain too). The synchronous path only runs when
  deferral never engaged (disabled, stage `busy` ~6 frames behind, or
  the adaptive shutoff: 8 consecutive take-misses -> 64 flips off).
  `defer_mark` after each sync/direct present suppresses stale stages.
  Fixed a real two-pusher race: `push_cmd`'s QUEUE_CAP check now lives
  inside SUBMIT_LOCK with a drain-and-retry loop — the emulation-thread
  copy is the first non-producer pusher. THESEUS_NO_DEFER disables.
  Repro: `RUST_LOG=warn THESEUS_HEADLESS=1 THESEUS_RPL_PROBE=1
  THESEUS_FLUSH_STATS=1 THESEUS_INJECT_VKEY=... ./target/fast/mm2
  /tmp/mm2g` -> in-race drain `flip: ns≈1.0-1.9s/5s` vs `2.3-2.4s`
  baseline, `defer_ok≈230-530/5s defer_busy≈10`, in-race flips
  ~140-175/s vs ~130 baseline under heavy external load (wibo strays,
  load avg ~9 — absolute numbers unreliable); menus fully deferred
  (`flip: calls=0`). Change:
  `win32/winapi/src/ddraw/d3d7.rs` (`CopyJob`/`Stage`/`STAGES`,
  `render_copy`, `defer_*`, `push_cmd` cap race), `ddraw.rs`
  (`pixels_to_rgba` split, `flip` deferred path, `present` mark,
  `FLIP_N` module scope, `THESEUS_STAGE_DUMP` diag), `ddraw7.rs`
  (pre-flip flush removed — `flip` owns it). A staged-frame dump at
  flip 8000 showed a complete, untorn menu screen — the snapshot
  ordering is verified end-to-end. Check: `check.sh: OK (fmt 3 files,
  clippy+test winapi, build mm2, whitespace)`; 275 tests pass. Next:
  producer is only ~50% busy in-race (`prod_ms` counter) — NOT the
  bound; the remaining cost is guest compute (~60% of main): the deep
  redesigns noted earlier (register-locals / shadow stack) are the
  only levers left, or accept the plateau.
- 2026-09-18 deferral thrash: drop the 8-miss adaptive shutoff: What:
  `DEFER_MISS_STREAK`/`DEFER_OFF_UNTIL` converted a lagging stage ring
  into ~64 forced sync drains (~300 flips/5s, ~1.3s/5s of main-thread
  `run_rows`), and each drain's `defer_mark` staled the in-flight
  copies so re-engagement missed again — a ~1Hz thrash loop. Misses
  while copies are in flight are latency, not deadlock; the
  `stage.busy` fallback already bounds a saturated ring. Shutoff
  removed; sync flips now equal `defer_busy` (~14-33/5s), drain time
  ~0.25s/5s. Repro: London roam 95s -> RPL[60600] (in-race 7680) vs
  same-window baseline RPL[42480] (in-race 6360); machine under
  desktop load so absolute numbers are depressed for both. Change:
  `win32/winapi/src/ddraw/d3d7.rs` (shutoff statics gone; FLUSH_STATS
  gains defer_early/miss/stale), `ddraw.rs` (defer_take signature).
  Check: `check.sh: OK (fmt 2 files, clippy+test winapi, build mm2,
  whitespace)`; 275 tests pass. Next: re-sample — expect main thread
  to be guest-dominated now; copy completion latency (enq_qlen~330)
  still leaves ~65% of takes missing (presented rate ~60/s).
- 2026-09-18 raster pipeline: split expand off the submit order: What:
  the single producer thread did expand+submit serially (~72% busy,
  guest yield ~14% at PENDING_CAP). Now a 1-3 thread expander pool
  turns PendingDraws into DrawCmds while a dedicated submitter applies
  a seq-ordered reorder map — hazard checks, pending merges, and queue
  appends see dispatch order exactly; expander bursts use batched
  pops + per-job posts to keep seq gaps tight. Repro: London roam
  150s -> RPL[66480] in-race 14760; under load ~5-6 the backpressure
  yield is ~11% (was ~14%) and in-race `flush_raster_at` callsites
  dropped to ~0 per window — the fed queue completes deferred copies
  before stages go busy. Frame dump under the new pipeline is
  unchanged (correct city view). Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1
  files, clippy+test winapi, build mm2, whitespace)`; 275 tests pass.
  Next: guest compute ~65% of main — register-locals/shadow-stack in
  generated dispatch remain the only big levers.
- 2026-09-18 register-locals in generated blocks: REVERTED after
  benchmarking. What: bound the 8 GPRs to block-local vars at entry and
  synced at exits/helpers (push/pop/leave inlined on `esp`), on the theory
  that ~30-40% of block instructions are `ctx.cpu.regs.*` traffic that
  callee-clobbered fields force to reload. Repro (same-window A/B, London
  roam 120s, `RUST_LOG=warn THESEUS_HEADLESS=1 THESEUS_RPL_PROBE=1
  THESEUS_INJECT_VKEY="0x28@15000,0x0d@17500"
  THESEUS_INJECT_CLICK="62,73@25000;535,447@43000;530,440@45000"`):
  baseline RPL[63360] in-race 10440 vs locals RPL[63000] in-race 10080 —
  ~-0.6% total, ~-3.5% in-race, i.e. flat-to-negative: the unconditional
  8-store + 8-load edge sync costs what the interior saves, and LLVM was
  already scheduling the field accesses well. Stashed as
  `reglocals-flat-rejected`. Change: none kept (tc codegen reverted).
  Check: `check.sh: OK (fmt 0 files, whitespace)` on the revert tree.
  Next: the remaining edge-cost
  variant (`x_c(ctx, regs..)` args) is the only untested form of this
  idea; otherwise the main thread is genuinely guest-bound — look at
  dispatch/shadow-stack or accept guest compute as the floor.
- 2026-09-18 deferred BltFast through the raster queue: What: blit
  copies (~48k/s, 97% src-color-keyed, all dst=render-target) no longer
  drain the raster queue per call. `BltFast`'s upfront
  `flush_raster_at` is gone; `blit_copy`'s plain same-format path (now
  admitting a src color key) enqueues a `FillMode::Copy` row-copy job
  via new `defer_blit`, keyed to absolute destination rows by new
  `FillJob.row0` so it class-aligns with draws. `ProdJob::Cmd`/
  `ReadyJob::Fill` carry (write,read) span pairs; `submit_fill`
  hazards new reads vs queued writes and new writes vs queued texture
  reads, then merges consecutive fills into the pending cmd under
  `MERGE_FILL_CAP` (cross-term disjointness only — overlapping dst
  writes are class-aligned). Window targets, dst-keyed, stretched, and
  overlapping blits still flush+copy synchronously. Repro: same-window
  A/B (London roam 120s, headless, RPL probe): baseline RPL[64080]
  in-race 53280 vs deferred RPL[143040] in-race 132240 — ~2.2x total
  flip throughput; flushstats show `blt` flushes dropped ~242k->~0 per
  window (was ~0.75s/5s stall). Change: `win32/winapi/src/ddraw/
  d3d7.rs`, `ddraw.rs`, `ddraw7.rs`. Check: `check.sh: OK (fmt 1
  files, clippy+test winapi, build mm2, whitespace)`; 275 tests pass.
  Next: `flip` fallback drains (~750x/5s) when the deferred-present
  stage ring falls behind the deeper queue; guest call32_x86 remains
  the main-thread majority.
- 2026-09-19 post-Enter raster wedge was self-inflicted diagnostics:
  What: the "post-Enter stall" — main parked in `producer_barrier`
  while the submitter starved on a permanently-held `READY` — traced
  to the session's own `barrier stuck`/`flush loop` debug `eprintln!`s,
  which locked `READY` twice inside one macro; the arg temporaries live
  to the end of the statement, so the second `READY.lock()` deadlocked
  on the first, freezing the ordered consumer exactly when the
  transition's Lock barrier waited longest (~1M spins). Removed all
  session instrumentation (watchdog, site tags, dispatch counters,
  BltFast/Lock flood logs) and kept one real fix: `expand_and_post`
  now runs `expand_pd` BEFORE taking `READY`, so expansion (which can
  lock `PD_VECS` and run long) no longer starves the submitter.
  Repro: `RUST_LOG=warn THESEUS_HEADLESS=1
  THESEUS_INJECT_VKEY="0x0d@12000,0x0d@17000"` — the Enter transition
  now completes deterministically (`City = London`, `JoinLobbySession`,
  `Just before GameLoop`, correct rendered menu) where it wedged
  before; two runs plus a 130s idle soak, no freeze. Injected menu
  navigation to a race remains unverified — the injected-input
  non-navigation is the known open finding (commit 4704624c), not a
  regression here. Change: `win32/winapi/src/ddraw/d3d7.rs`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: audit remaining multi-lock temporaries (none
  found) and the ~3M `BltFast`/`ProdJob::Cmd` menu-glyph flood, which
  still makes every Lock-driven barrier drain the whole backlog.
- 2026-09-19 raster flush wedge was a stale `PENDING_ACTIVE`, not a
  flood: What: the post-input `Lock -> flush_raster` stall — main
  thread spinning `producer_barrier` while raster workers sat idle —
  traced to `submit_fill` leaving `PENDING_ACTIVE` set with no draw
  held back. Its hazard and copy paths push the prior pending draw
  plus the new command and return, but never re-store a `PENDING_DRAW`
  nor clear the flag — so once a BltFast burst tripped a span hazard
  (`ready_min=None rlen=0 expandq=0 qlen=0 done==seq act=true`), the
  flag stayed true forever and every later flush's
  `PEND_DONE==PEND_SEQ && !PENDING_ACTIVE` fast-path never passed:
  `producer_barrier` dispatched `Barrier` jobs in a loop that each
  completed but could never settle `PENDING_ACTIVE`. Fix: clear
  `PENDING_ACTIVE` on both no-hold-back `submit_fill` returns, after
  the pushes publish. While there: `SUBMIT_BURST_CAP` (512) bounds the
  submitter's READY drain — a flood otherwise accumulates the whole
  backlog in `burst` (observed 1.28M jobs) without ever running the
  `PEND_DONE` step — and the existing producer backpressure
  (`PEND_SEQ - PEND_DONE >= PENDING_CAP`) is now shared by the
  `ProdJob::Cmd` flood paths (`defer_blit`, the Clear fill) via a new
  `wait_backpressure`, so a blit storm can no longer race the guest
  ~2M jobs ahead of the submitter. Repro: `RUST_LOG=warn
  THESEUS_HEADLESS=1 THESEUS_INJECT_VKEY="0x0d@12000"
  ./target/fast/mm2 game` — the post-Enter `Lock` flush now completes
  and the guest stays in `Flip`/PeekMessage instead of a 0%-CPU wedge;
  `Peek` calls continue past t=12000 where they previously stopped,
  and injected `0x1b` still opens QUIT from the menu. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: in-race the 3D
  world renders all-sky. Verified the wedge is gone — injected input
  navigates end-to-end headless (`THESEUS_INJECT_CLICK`
  menu->RACES->SELECT VEHICLE->GO DRIVE->running race; `0x1b` opens
  QUIT from the menu; in-race `0x1b` pauses). But the 3D scene draws
  nothing: world meshes DO submit (`DrawIndexedPrimitive` vc=68
  ic=129, fvf=0x1c4 XYZRHW) with on-screen screen-space verts
  (vbbox ~(215,130)-(286,190)) to the SAME presented rt (0x6b6430) as
  the minimap/HUD which DO appear — yet produce zero pixels. Not a
  depth issue (THESEUS_NOZ still all-sky), not fog (FOGENABLE=0),
  not cull (CULLMODE=NONE). Root cause narrowed: the guest does
  ~24 `BeginScene -> Clear -> EndScene` cycles PER FRAME (~130k/run),
  most EMPTY of draws, each Clear wiping rt=0x6b6430 to the fog
  color (0xffead6c6). World meshes DO rasterize (textured, 400-5000
  px each, correct screen coords) but land between the clears and
  get wiped before present. The Clear skip (`skip = in_scene &&
  drew`, d3d7.rs:1388) only fires mid-scene — the wiping Clears run
  AFTER EndScene (in_scene=false), so skip stays false and each
  does a full color fill. Next: figure out why the guest loops empty
  BeginScene/Clear/EndScene (a render-state or surface-return value
  the guest polls may be wrong, or a deferred-pipeline ordering
  regression), and whether the world pass should be a single scene
  whose draws survive to present.
- 2026-09-19 deferred present raced the draw stream (in-race all-sky
  candidate): What: `defer_flip_copy` pushed the back-buffer copy via
  `submit_fill` directly on the emulation thread, bypassing the
  producer's seq-ordered READY channel — so with draws still
  expanding or awaiting submission, the copy landed in the raster
  queue BEFORE them, read an earlier cut of the back buffer, and
  presented it (missing the draw-stream tail; a deep-enough backlog —
  e.g. a transition blit-flood still draining at race start — makes
  the cut just-cleared = all-sky). The missed draws landed on the
  buffer later and the next frame-top Clear wiped them unpresented,
  matching "world meshes rasterize but get wiped before present".
  Evidence: on the pre-fix build under forced backlog
  (THESEUS_PAR_THREADS=2/4 + THESEUS_NO_STEAL) FLUSH_STATS shows
  `enq_pend` up to ~132 jobs in-flight at flip enqueue — the copy
  overtook them every flip. Correction to the prior entry's frame
  structure: an in-race traced run shows the guest issues exactly 1
  BeginScene + 2 Clear + 57-919 draws per flip over 338 flips (not
  ~24 empty scenes — that count mixed in the menu/transition loop
  where empty scenes legitimately run, menus drawing via BltFast).
  Fix: route the copy through `dispatch_job(ProdJob::Cmd)` like
  `defer_blit` already does, so it submits after every draw
  dispatched for the frame; the `no_producer` path keeps the direct
  `submit_fill` (already ordered on-thread, emu-side pushes precede
  the flip). A/B: 810 old-build frames + 268 fixed-build frames under
  forced backlog — zero all-sky on EITHER (the full all-sky needs a
  deeper backlog than this machine produces; the proven fix removes
  the overtaking). Same in-race defer throughput (defer_ok ~3.5k per
  window) — no regression. Repro/verify:
  `RUST_LOG=warn THESEUS_HEADLESS=1 THESEUS_FRAME_DUMP_EVERY=300
  THESEUS_FRAME_DUMP=/tmp/mm2v.ppm THESEUS_INJECT_VKEY="0x28@15000,
  0x0d@17500" THESEUS_INJECT_CLICK="625,229@22000;110,102@26000;
  535,447@43000;530,440@45000" ./target/fast/mm2 game` — London
  Blitz in-race frame dump shows the full city, checkpoint banner,
  cab, opponents, minimap, HUD; ~90 flips/s. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: live-display confirmation that a heavy London
  race no longer flashes sky; the deferred copy now presents ~1
  frame behind (defer_take takes the newest ready stage).
- 2026-09-19 Clear was not viewport-scoped: What: `IDirect3DDevice7::
  Clear(count=0)` filled the WHOLE render target + z-buffer instead of
  the active viewport — D3D7 scopes every clear to the viewport
  (wined3d derives `draw_rect` from it; explicit rects are
  intersected too). The game relies on this: traced `SetViewport`
  shows three live viewports — main `640x480`, minimap
  `124x110@499,360`, loading band `607x192@32,55` — and Clear runs
  under each (~140k loading-band + ~5.7k minimap clears per run).
  The per-frame sequence is `VP main -> Clear -> VP minimap ->
  Clear(skip=zbuf) -> draws -> flip`, so the minimap's mid-scene
  depth refresh was wiping the full zbuf — masked only because the
  world pass had already emitted its pixels and nothing later
  z-tests world depth. Now `clear_regions` resolves the coverage
  (viewport rect, or whole surface when no viewport is set) and both
  paths honor it: the deferred fill builds a row-band FillJob per
  region (`row0`/`row_bytes`/`rows` scoped), the immediate path fills
  the clipped rects; empty result = no clear. Repro: `RUST_LOG=debug
  THESEUS_HEADLESS=1 THESEUS_INJECT_VKEY=... ./target/fast/mm2 game`
  -> Clear-by-viewport histogram showed `(32,55,607,192)`x140647,
  `(0,0,640,480)`x5758, `(499,360,124,110)`x5757. Verify: London
  Blitz run, 377 dumped frames — menus, in-race world, minimap, HUD
  all render; zero >50% single-color frames. Change:
  `win32/winapi/src/ddraw/d3d7.rs` (+`clear_regions`, unit test).
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`; 276 tests pass. Next: `ulock_*`/`vpcab_desc`/
  `ama_rank_desc` nodeGetBitmap misses verified absent from all 4
  archives — authentic content gap, not a Theseus bug.
- 2026-09-19 GuestMem alloca escape blocked all tail calls: What: any
  generated block containing `__mem.write()` inlined to a cold
  `watch_log(&self)`/`watch_val_log(&self)` call that passed `&__mem`,
  escaping the function's `%__mem` alloca — LLVM then refused to mark
  ANY of that function's tail-position block dispatches `tail`. Result:
  21,235 real `bl` edges to generated blocks (incl. 362 self-calls,
  e.g. the hot x4b627c matrix loop) each building a native frame, kept
  bounded only by the `cpu.hops` counter. Passing the watch fields by
  value keeps `%__mem` local -> every tail gets `tail`, TRE folds
  self-calls into internal `b` loops (x4b627c now `b.ne` to +0x38,
  `__mem` loads hoisted out), and sibcalls cover the rest. Disasm
  recount: `bl` to gen-fn start 21,235 -> 0, self-`bl` 362 -> 0,
  sibcall `b` 56,967 -> 78,111. Repro/A-B: `RUST_LOG=warn
  THESEUS_HEADLESS=1 THESEUS_RPL_PROBE=1 THESEUS_INJECT_VKEY=
  "0x28@15000,0x0d@17500" THESEUS_INJECT_CLICK="62,73@25000;535,447@
  43000;530,440@45000" ./target/fast/mm2 /tmp/mm2g` timestamped 100 s
  idle-machine runs — guest-bound menu/setup phase 181,200 -> 185,400
  flips (+2.3%, first 10 s bucket +8.5%); in-race identical ~110
  flips/s (wall-paced idle car, not guest-bound). Change:
  `runtime/src/memory.rs` (watch_log/watch_val_log now take base/len/
  watch fields by value). Check: `check.sh: OK (fmt 1 files,
  clippy+test runtime, build mm2, whitespace)`. Next: in-race flip
  rate is paced, so guest-dispatch wins no longer move RPL there —
  next lever is the paced path itself or remaining `call32_x86`
  entry/indirect-dispatch overhead.
- 2026-09-19 In-race world draws never took the NEON span kernel: What:
  every in-race `DrawIndexedPrimitive` programs the texture stage as
  `SELECTARG1(TEXTURE)` on both pipes (`cop=2 ca1=2 aop=2 aa1=2`, blend
  pairs 5/6 or 2/2, flat, 16bpp RGB565+Z16), but the fast-path gate only
  accepted `tex_mod_diff` — so `neon_px` was 0 and all ~160M px/frame ran
  the scalar loop at ~60-100 cyc/px, leaving the main thread ~39% parked
  in `wait_backpressure`. Added a `tex_only` mode to `FastSpan`: texel
  is the color and texel alpha is `sa`; the diffuse interpolation and
  the *d/255 product become dead work and are skipped. Gate now accepts
  `tex_mod_diff || (color_op==2 && color_arg1==2 && alpha_op==2 &&
  alpha_arg1==2)` — arg modifiers/other ops still route scalar.
  Repro/A-B: same scripted London drive with `THESEUS_INJECT_HOLD=
  "0x26@55000"` (VK_UP held, car drives) — in-race flip rate ~108/s ->
  ~170/s; `THESEUS_FLUSH_PROF=1` shows `neon_px~160M scalar_px=0`; a
  frame dump at t~85s renders the correct cab/buildings/HUD. Change:
  `win32/winapi/src/ddraw/d3d7.rs` (`tex_only` field + gate + kernel
  skip, `THESEUS_NEON_DIAG` knob, both bit-exact tests now alternate
  MODULATE/SELECTARG1). Check: `cargo test -p winapi --lib bit_for_bit`
  2/2 pass byte-identical. Next: residual ~30% main-thread backpressure
  vs queue depth, or `call32_x86` entry/indirect-dispatch overhead.
- 2026-09-19 Idle pipeline waits now steal work instead of yielding:
  What: `wait_backpressure` pure-yielded once EXPAND_Q emptied, and
  `producer_barrier` (the Load/hazard flush tail) always yielded — but
  the real tail is raster drain plus expansion, all claimable by any
  thread. The emulation thread now runs `steal_expand_batch` (pop up to
  8 PendingDraws, expand, post READY — extracted from the existing
  inline steal) then `steal_raster_class` (`claim_class(MAIN_OWNER)` +
  `run_class(..., pool.mem(), None)` — the same contract
  `drain_queued`'s flush caller uses, so concurrent MAIN_OWNER is safe:
  CAS claim + fold-before-reclaim). `producer_barrier`'s two waits get
  the same pair. Repro/A-B: scripted London drive
  `THESEUS_INJECT_HOLD="0x26@55000"`, timestamped RPL — in-race ~170/s
  -> ~200/s, loading bucket ~1344 -> ~1800/s; the in-race sample shows
  the guest's "wait" now lands inside `run_class`->`FastSpan::run_rows`
  (real NEON raster work), the Load flush yield gone from the profile.
  Frame dump renders the cab/chase scene correctly. Change:
  `win32/winapi/src/ddraw/d3d7.rs` (+steal_expand_batch/
  steal_raster_class, used by wait_backpressure + producer_barrier).
  Check: `check.sh` pending.
- 2026-09-19 Bench now matches the in-race state; LUT-free texel decode
  is a wash: What: `raster_mm2_shape_bench` rendered a MODULATE+point
  workload, not the real in-race one — retargeted it to the measured
  dominant state (SELECTARG1(TEXTURE) both pipes, SRCALPHA/INVSRCALPHA,
  flat, LINEAR min+mag, tfmt 0/2) so it times the hot path (~31 cyc/px
  bilinear vs ~18 point). `THESEUS_NEON_DIAG` now also logs each
  distinct admitted combo once ("NEON ok mag=.. min=.. tfmt=..").
  Tried replacing the 256KB TEXEL_DECODE LUT in `gather_point`/
  `gather_linear` with a NEON `decode4` channel expansion — bench
  regressed ~10% (174->192ms) and in-race RPL was unchanged, so the
  scalar texel loads, not the LUT, are the gather cost; reverted.
  Repro: `cargo test -p winapi --lib raster_mm2_shape_bench --release
  -- --ignored --nocapture`. Change: `win32/winapi/src/ddraw/d3d7.rs`
  (bench state, NEON-ok diag). Check: `check.sh` pending.
- 2026-09-19 `IDirect3DDevice7::Load` no longer flushes the raster
  queue: What: the device `Load` ran `flush_raster_at("load")` before
  its per-mip-level `blit_copy` calls — ~3.6k calls/s in-race, ~1.27s
  of drain per 5s window (~25% of the main thread). The flush was a
  pre-deferral leftover: `blit_copy` already owns the hazard — the
  same-format path defers through `defer_blit`/`submit_fill` (write
  spans checked vs queued texture reads, read spans vs queued writes)
  and the staged path flushes itself. Removed it; the mip-cascade
  copies now ride the ordered queue like BltFast. Repro: scripted SF
  cruise (`THESEUS_FLUSH_STATS=1`, RACES->CRUISE->VEHICLE->GO DRIVE,
  VK_UP hold) — `load` site gone (calls 18160 -> 0 per window), RPL
  215k vs 212k baseline at comparable wall time (noise-level), and
  dumped in-race frames render fully textured city + cab. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: re-sample the
  main thread — `submit_draw`'s untagged hazard flushes and the
  deferred-copy `wait_backpressure` are the remaining drains.
- 2026-09-19 present snapshot + lock-free ordered READY ring: What: (a)
  the deferred-present path held `Stage.buf` across the RGBA convert +
  SDL upload + `host.render`, so `render_copy` claimants stalled behind
  the presenter; it now copies the staged frame into a surface-owned
  `present_scratch` under a short lock and converts/uploads after
  release. (b) `READY`'s BTreeMap+mutex is now `READY_RING` — dense
  seqs index `READY_CAP` slots (`seq % CAP`); `wait_backpressure`
  bounds the in-flight window below the cap, so posters pay one atomic
  store and the submitter consumes strictly in seq order with no lock.
  The mutex survives only as the condvar's lost-wakeup pairing, taken
  on the signal path when `READY_WAITING`/`EXPAND_WAITING` (gated
  waiter counters) say someone's asleep. (c) consumers spin on the
  lock-free `EXPAND_LEN` hint / the ring slot itself before parking —
  no lock traffic while idle. Repro: scripted SF cruise 100s A/B ->
  RPL 21240/21000 vs 19920 baseline (+~6%); dumped in-race frames
  render the textured city + cab + crash text correctly; `dispatch_job`
  READY-path lock waits gone, remaining waits are `EXPAND_Q`.
  Change: `win32/winapi/src/ddraw/{ddraw,d3d7}.rs`. Check: `check.sh: OK
  (fmt 2 files, clippy+test winapi, build mm2, whitespace)`; 277 tests
  pass. Next: `EXPAND_Q` still convoys (producer push vs batch pop);
  `call32_x86` remains the main-thread majority.
- 2026-09-19 `EXPAND_Q` VecDeque+mutex -> seq-ordinal slot ring: What:
  the remaining `dispatch_job` waits were the producer push convoying
  against expander batch-pops on the queue mutex. The ring mirrors
  `READY_RING`: a single producer posts `ExpandJob` slots at a
  draw-ordinal tail; consumers claim the head ordinal by CAS and only
  take slots they saw filled, so the shared wait predicate
  "slot[head] non-null" keeps `notify_one` correct. `steal_expand_batch`
  claims the same way. Parking still pairs `EXPAND_WAITING` with a
  pairing lock on the signal path only. Repro: scripted SF cruise 100s
  -> RPL 21480 vs 21240/21000 prior build and 19920 baseline; dispatch
  mutex-waits ~50/6s vs ~250/8s before; dumped in-race frame correct
  (crash screen: cab + cop car + SLEEP WITH THE FISHES text). Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`; 277 tests pass. Next:
  `call32_x86` guest dispatch remains ~the whole main thread;
  rasterize vertex fetch / `submit_draw` merges are the API-side tail.
- 2026-09-19 FPU `st_offset` clamp is provably in-bounds; wrap variant
  regressed: What: the hottest generated leaf (~10% of the main thread)
  is the game's 3x4 transform — every `get`/`set` paid an underflow
  branch plus an `st[]` bounds panic edge, and `st_top` still reloads
  after each guest store (the `GuestMem` aliasing problem — a fix needs
  per-block FPU caching in tc, not runtime). `st_offset` now returns
  `new.min(7)` so the index is provably < 8 and the array bounds check
  is gone; `exception` is `#[cold]`. NOTE: a mod-8 wrap (`& 7`) instead
  of the clamp — matching real x87 addressing — changed observable
  behavior and ran the idle menu at ~1200/s vs ~5100/s; reverted.
  Repro: idle-menu flip rate (`RUST_LOG=warn THESEUS_HEADLESS=1
  THESEUS_RPL_PROBE=1`, no injects, t=35-75s) — min7 4970/4950 vs
  reverted-baseline 5112/5124, noise-level; disasm shows one cold
  branch per access instead of branch+panic edge. Change:
  `runtime/src/fpu.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test runtime, build mm2, whitespace)`. Next: per-block
  `st_top`/`st` caching in tc codegen (same shape as `GuestMem`), or
  the remaining `rasterize` verts_raw snapshot copies.
- 2026-09-19 `__fpu` block-local FPU snapshot + raster-queue lost-wakeup
  fence: What: generated blocks that touch the FPU now emit
  `let mut __fpu = ctx.cpu.fpu;` (`FPU` is `Clone + Copy`) and run every
  fld/fmul/fstp/get/set against the local, so `st_top`/`st[]` stay in
  host registers — disasm of the hot 3x4-transform block shows `fmul
  d8,d8,d0`/`fadd d8,d8,d9` across ops instead of reloading `ctx` per
  instruction. `line()` wraps any emitted line that can observe ctx —
  `(ctx)`-arg calls, `Cont(`/returns, `ctx.call_builtin`/trace dumps,
  and bare `ctx.<method>(..)` tail expressions — in
  `ctx.cpu.fpu = __fpu;`/`__fpu = ctx.cpu.fpu;` (flush-only at exits).
  Two failed steps inside the milestone, both reproduced and fixed:
  (1) an all-`ctx.<method>` observer set flushed/reloaded around every
  `push32`/`pop32`/`ret32` — ~150k extra struct copies, a propulator
  loop ran ~100x slow (99% CPU, no progress); (2) the narrowed set
  missed `ctx.ret32(0)`-style bare tail expressions — ret exits skipped
  the flush, the next block snapshotted stale FPU state, and the menu
  path deterministically hit `call [ecx+14h]` on a null vtable
  (`jmp to null ptr`, frames `00532931 004ed30a 005047e8 ...`).
  Separately, an lldb attach on a wedged run (main thread yield-looping
  in `producer_barrier`, all workers parked) showed READY[11] holding a
  posted job while the submitter slept on `READY_CV`: the classic
  Dekker hole — `slot.store(Release)` can still be in the store buffer
  when a relaxed `WAITING`-count load completes, so the poster skips
  `notify` while the waiter already rechecked-and-slept. `fence(SeqCst)`
  now orders the slot/`qlen` store before the waiter-count check at
  `ready_post`, the EXPAND post in `dispatch_job`, the producer push,
  and the `drain_queued` wake gate. Repro: scripted SF roam
  (vkey 0x28@15s,0x0d@17.5s; clicks 62,73@25s 535,447@43s 530,440@45s;
  hold 0x26@55s) — pre-fix builds hung in propulator (broad observers)
  or crashed at 0x4ae598 (missed ret-tails); this build completed
  propulator in ~5s, `AIMAP.Init: Done!`, `Just before GameLoop:
  13.7M`, in-race ~96 flips/s sustained with `car=` tracking and a
  correct frame dump (SF police car, license plate, fog, textured
  buildings). Idle-menu flip rate ~4930-5040/s under residual load
  (load ~9, cooling from 31); earlier clean-machine A/B had the
  over-flush build at ~5640/s vs ~5110/s baseline, so the local-op win
  holds and the fences cost ~nothing. Change: `runtime/src/fpu.rs`
  (`#[derive(Clone, Copy)]`), `tc/src/codegen/fpu.rs` (all emissions ->
  `__fpu`, `is_fpu_mnemonic`), `tc/src/codegen/mod.rs` (`fpu_local`,
  `fpu_observer`, decl emission, test expectations),
  `win32/winapi/src/ddraw/d3d7.rs` (four `fence(SeqCst)` sites).
  Check: `check.sh: OK (fmt 4 files, clippy+test runtime tc winapi,
  translate 93.8%/99345 blocks, build mm2, whitespace)`. Next:
  `call32_x86` guest dispatch still dominates the
  main thread; `producer_barrier`'s yield loop and submitter burst size
  are the remaining queue-side tail.
- 2026-09-19 submitter per-job clock reads + per-job PEND_DONE bump
  removed: What: the raster submitter ran `Instant::now()` twice per
  dispatched job for `PROD_BUSY_NS`, which is only consumed under
  `THESEUS_FLUSH_PROF`, and bumped `PEND_DONE` once per job — a fetch_add
  RMW against the barrier's polling loop. The clock reads now gate
  behind `ENV_KNOBS.flush_prof` and `PEND_DONE` bumps once per drained
  burst (waiters only observe the total, and a burst drain is bounded
  by `SUBMIT_BURST_CAP`). Repro: scripted SF roam on the post-fence
  build — GameLoop reached, `AIMAP.Init: Done!`, in-race car tracking,
  RPL ~203k at ~95s; no wedge, no null jump. Change:
  `win32/winapi/src/ddraw/d3d7.rs` (submitter drain loop). Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: `call32_x86` trampoline dispatch is the remaining
  main-thread bulk — superblocks or a tighter Cont fast path are the
  structural options.
- 2026-09-19 Flat-module stack helpers drop the dead real_mode branch at
  ~150k sites: What: `push32`/`pop32`/`ret32`/`leave` all open with
  `if self.cpu.real_mode { ss:sp path }` — a field load + never-taken
  branch plus a whole inlined cold arm at every site (disasm of an
  outlined `push32` copy: `ldrb real_mode; tbz` gate + ~136 bytes of
  dead ss:sp path, ~60% of the function). `cpu.real_mode` is only set
  by `dos/` targets — a Windows module can never enter it (winapi even
  `assert!(!real_mode)` at start). Added `push32_flat`/`pop32_flat`/
  `ret32_flat`/`leave_flat` (esp-only bodies) in `runtime/src/ops/` and
  tc now emits them for `!module.is_dos()`: generated mm2 code went from
  110,862 `push32` + 26,261 `pop32` + 12,758 `ret32` + 134 `leave` to
  100% `*_flat` (0 non-flat sites remain). DOS modules unchanged —
  `push16`/`pop16`/`ret16`/`retf*`/`iret*`/`enter`/`pushad` keep the
  shared forms (near-absent in mm2: 1 push16, 1 popad, 0 ret16).
  Repro/A-B: scripted SF roam (vkey 0x28@15s,0x0d@17.5s; clicks
  62,73@25s 535,447@43s 530,440@45s; hold 0x26@55s), timestamped 95s —
  menu phase ~4726 flips/s, race reached at ~51s, in-race ~194 flips/s
  with `car=` tracking under load ~11.7 (baseline ~204k RPL total vs
  ~198k here — within load noise; the win is the removed
  load+branch+cold-arm per op, not a measured rate). Correctness:
  tc tests updated for the new names, `cargo test -p tc -p runtime`
  339/339 pass, full run plays end-to-end. Change:
  `runtime/src/ops/{misc,control_flow}.rs` (+4 flat helpers),
  `tc/src/codegen/{misc,control_flow,mod}.rs` (name selection on
  `!is_dos()` + test expectations). Check: `check.sh: OK (fmt 5 files,
  clippy+test runtime tc, translate, build mm2, whitespace)`. Next:
  per-4px-chunk costs in `FastSpan::run_rows` are the ~81% all-CPU
  bound; the `vdivq` for `1/wsum` and the per-lane `mip_pick` calls
  (tri_tex=None path) are the remaining fixed costs, or the
  `wait_backpressure` pure-yield tail (~4% of main) could park on a CV.
- 2026-09-19 NEON span kernel: dead per-chunk values skipped for
  const_w/no-z draws: What: measured `THESEUS_FLUSH_PROF` in-race —
  `neon_px_pp` (per-pixel mip pick, `tri_tex=None`) is <0.5% of NEON
  pixels, so ~all in-race tris have uniform w (`tri_tex=Some`). In that
  common chunk `wsum`/`uaff`/`vaff`/`wnz` were computed but dead
  (persp is uniform; fog_f is row-constant), and `w0v..gamma` fed only
  `znum` inside `if zrow_ok`. Now `wsum`/`wnz` compute only when
  `const_w==0 || (fog_linear && fog_f.is_none())` (for const_w, wnz is
  the all-ones constant — the fog mix still consumes it), `uaff`/`vaff`
  only when `const_w==0`, and the barycentric weight block moved inside
  `if zrow_ok`. Caught by the bit-exact test once: the first attempt
  zeroed `wnz` for const_w tris, but `vbsl(wnz16, mix, c)` in the
  fog_f=Some arm needs all-ones — fixed. Repro/A-B:
  `cargo test -p winapi --lib raster_mm2_shape_bench --release
  -- --ignored --nocapture` — serial 171.3 -> 168.6/168.5 ms/iter
  (+~1.6%, stable across runs); `simd_span_kernel_matches_scalar_
  bit_for_bit` passes (62-diff regression caught + fixed pre-commit).
  Change: `win32/winapi/src/ddraw/d3d7.rs` (gated wsum/wnz/uaff/vaff,
  w-block inside zrow_ok). Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`; 276 tests pass. Next:
  the 16 dependent texel+LUT loads per linear chunk are the largest
  single kernel cost — a shadow decoded-RGBA texture copy (dirty-marked
  on Unlock/Blt/Load) would halve them, but needs write-invalidation
  tracking; in-race `Load` call rate must be checked first.
- 2026-09-19 remap_axis_pair fusion + deferred pass spill: What: two
  per-chunk fixed costs in `FastSpan::run_rows`. (a) `gather_linear`
  called `remap_axis` four times (x0/x0+1/y0/y0+1) — each ~4 mask ops +
  a `vminvq` all-lanes check. `remap_axis_pair` now proves both taps
  in-range with one mask (`lo in [0, n-2]`) and returns `(lo, lo+1)`;
  the slow path still calls `remap_axis` per tap. ~8 vec ops saved per
  linear chunk. (b) `pass` spilled to `pass_a` on every chunk though
  only the out-of-bounds gather arms and the mixed-mip fallback read
  it — the store now lives inside those arms (gathers take `pass` by
  value), and the three cold write-path arms (per-lane rd16 fallback,
  non-contiguous z-write, narrow store) declare their own. Repro/A-B:
  `raster_mm2_shape_bench` serial 168.6 -> 160.6/160.5 ms/iter (+~4.7%
  on top of the prior +1.6%; cumulative ~6.6% vs the 171.3 baseline);
  `simd_span_kernel_matches_scalar_bit_for_bit` passes; scripted SF
  roam reached `Loading level 'sf'`/`AIMAP.Init`/`car=` tracking to
  RPL ~204k@100s, no wedge. Change: `win32/winapi/src/ddraw/d3d7.rs`
  (+remap_axis_pair, pass_a into cold arms). Check: `check.sh: OK
  (fmt 1 files, clippy+test winapi, build mm2, whitespace)`. Next:
  the remaining per-chunk bulk is the 16 dependent texel+LUT loads;
  a decoded-RGBA shadow tex copy is the structural option but in-race
  `Load` runs ~3.6k calls/s through `blit_copy`, so invalidation would
  thrash unless Load's writes prove mostly no-ops — measure before
  building it.
- 2026-09-19 aligned-copy reads skip the submitter hazard flush: What:
  the submitter spent ~90% of samples in `submit_fill -> flush_raster ->
  run_class`: ~2-4k fill calls/5s with ~1.3-7.4k hazard flushes/5s.
  Counters showed every hazard was a `FillMode::Copy` (deferred blit)
  firing both directions — the game Blts full frames back->stage->front
  per frame (`src=0x6b6470 dst=0x750488` / `src=0x750488 dst=0x7e6490`,
  480x1280). A copy whose `dst_row0 == src_row0 (mod PLAN_MOD)` reads
  each src row in the same residue class its queued writers ran in —
  already ordered — so the drain was spurious. Read spans now carry an
  `unordered` flag (draws always true; copies true only when misaligned);
  `q_texs` stores it, merge-upgrades on range repeat, and both hazard
  directions skip ordered entries. Also fixed a latent deadlock: a fill
  pushing the pending draw left `PENDING_ACTIVE` true with the slot
  empty — a non-producer-thread flush looped forever (submitter only
  escaped via `is_producer`); the flag now clears right after the push.
  Repro: `THESEUS_FLUSH_STATS=1` SF scripted run — haz 7344->2/5s, all
  remaining hazards are real misaligned 1-row blits. New test
  `aligned_copy_reads_queued_writes_without_flush` covers both arms.
  Bench: shape_bench serial 163.7 vs 161.5 (unchanged — the bench is
  per-shape, not the queue). Check: `check.sh: OK (fmt 2 files,
  clippy+test winapi, build mm2, whitespace)`; 277 tests pass; SF run
  reached `AIMAP.Init: Done!`, no missing addrs. Change:
  `win32/winapi/src/ddraw/{d3d7,ddraw}.rs`. Next: re-sample in-race —
  producer `wait_backpressure` and `call32_x86` dispatch are the next
  suspects; also whether the ~2k fills/s themselves can shrink.
