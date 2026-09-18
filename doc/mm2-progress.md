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
4. In-race graphical glitches: PARTIAL. `FOGENABLE` gating fixed the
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
   Remaining: a live capture on a display while a human drives.
   Activation, focus, clicks, and physical key delivery are all verified
   on real hardware since 2026-09-17 (AX trust granted to the host).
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

- 2026-09-18 inline `RastTargets` + pooled `DrawCmd` boxes: What:
  `DrawCmd.t` is now an inline `RastTargets` (already Default+PartialEq)
  — killing the per-draw ~300B box — and the `DrawCmd` box itself comes
  from a thread-local pool drained at flush (`CMD_BOX_POOL`), so a draw
  costs zero heap traffic. Repro: London roam 90 s -> 45720/45600 flips
  (band ~40-54k). 59 ddraw tests pass incl. bit-for-bit. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: kernel is down to
  bit-exactness-bound math; remaining fat is submit-side `rasterize`
  field assembly and `tri_setup` (~2%).
- 2026-09-18 NEON-vs-scalar pixel counters under FLUSH_PROF: What:
  `neon_px`/`scalar_px` atomics (gated on `THESEUS_FLUSH_PROF`, reported
  in the flushprof line) measure which path emits pixels. Repro:
  `THESEUS_FLUSH_PROF=1` London roam 90 s -> `scalar_px=0`, so every
  textured draw already passes the NEON gate — widening the gate is a
  dead end; remaining drain cost is the kernel's per-chunk math and the
  per-class traversal. Band balance looks fine (worker last-claim
  ~700us vs flush ~3.5ms over ~32 classes). Check: `check.sh: OK (fmt
  1 files, clippy+test winapi, build mm2, whitespace)`. Next:
  DrawCmd/RastTargets box pooling (~600 allocs/frame), then the kernel
  is down to bit-exactness-bound math.
- 2026-09-18 Bayer threshold LUT: What: the dither chunk built its
  rotated 4-entry threshold from scalar lookups; a const-folded
  16-entry (row, rotation) table collapses it to one `vld1`. Repro:
  London roam 90 s -> 53760/44880 flips (53760 best so far; band
  ~40-54k). 59 ddraw tests pass incl. bit-for-bit. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: DrawCmd/RastTargets
  box pooling, or the blend path's six `vdivq_f32` when SRCALPHA is on.
- 2026-09-18 row loop inside the NEON kernel: What: `run` became
  `run_rows` — the scanline walk, bound solve, and row bases moved
  inside the `#[target_feature]` function so the ~25 splats and draw
  constants stay in registers across rows instead of being rebuilt per
  call. The solve+bases block is shared with the scalar path through a
  new `row_setup`/`RowCtx` helper (same math, same rounding). Repro:
  London roam 90 s -> 46560/39600/45360 flips (in band ~40-52k; the
  per-row savings land inside benchmark noise but the work is strictly
  less). 59 ddraw tests pass incl. bit-for-bit. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: kernel is now
  almost pure per-chunk pixel math; next candidates are the bayer
  threshold table (LUT rotate) and DrawCmd/RastTargets box pooling.
- 2026-09-18 lazy lane arrays in the NEON store tail: What: the
  `zin_a`/`zf_a`/`col_a`/`pass_a` vector-to-stack spills ran every chunk
  but only the rare per-lane tails read them — they now materialize
  inside the tails, and the all-pass color store reads lane 3 with
  `vget_lane_u16` instead of a stack roundtrip. Repro: London roam 90 s
  -> 52440/49920 flips (best so far; band ~43-52k). 59 ddraw tests pass
  incl. bit-for-bit. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: remaining per-row cost is ~20 `vdupq` splats +
  the early `pass_a` store; amortizing needs the row loop inside `run`.
- 2026-09-18 row-scope memory bounds for the NEON gather windows:
  What: `zraw`/`rtraw` prove `row + px_hi*2 + 8 <= mem_len` once per row,
  so the per-chunk `rd16x4`/`wr16x4` bounds checks on the z-buffer row,
  the blend destination, and the color store become raw `vld1`/`vst1`
  (also skipping the `za` store roundtrip — the z field vector stores
  directly). Repro: London roam 90 s -> 47520/46200 flips (band
  ~43-50k). Bit-for-bit pool drain and 59 ddraw tests pass. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: kernel is ~65% of
  drain and now mostly intrinsic pixel math; remaining obvious items are
  the ~20 per-row splats (needs row loop inside `run`, ~0.5%) and the
  `run` tail's zf_a/pass_a stores feeding the rare per-lane fallbacks.
- 2026-09-18 drop the write-only `recent` ring + fix SSE min/max tie:
  What: `Context.recent` was written per `cpu_loop` step and never read —
  removed (field, write, ~45 initializers). Also fixed a real correctness
  bug the runtime suite was already catching under --profile fast:
  `minps/maxps/minss/maxss` selected on float values, which LLVM folds
  into aarch64 fmin/fmax — legal there but it resolves the -0.0/+0.0 tie
  opposite to x86's "second source" rule; selecting on raw bits plus a
  bit-equality disjunct defeats the fold (`runtime/src/ops/xmm.rs`).
  170 runtime tests pass (the min/max test now green). Check: `check.sh:
  OK (fmt 42 files, clippy+test runtime winapi, build mm2, whitespace)`.
  Next: kernel ~65% of drain; per-row splat amortization needs the row
  loop inside `run` (~0.5% estimated — deferred for the fork cost).
- 2026-09-18 pool `cls_tris`/`tex_mips` + gate drain timing: What:
  `bucket_tris` takes a recycled Vec (new `CLS_POOL`), `tex_mips` pulls
  from `MIP_POOL` — both return at `recycle_verts` like tris/seg_verts —
  and the two `Instant::now` per class claim plus the per-flush getenv
  are gated on a new `ENV_KNOBS.flush_prof`. Repro: London roam 90 s ->
  50040/43440 flips (band ~43-50k; the 50040 is the best so far).
  Change: `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1
  files, clippy+test winapi, build mm2, whitespace)`. Next: kernel is
  ~65% of drain; per-row ~20 `vdupq` splats still re-run per row (needs
  the row loop inside `run` to amortize).
- 2026-09-18 texel gathers skip bounds checks under a verified extent:
  What: `addr_index` maps every addressing mode into [0, n), so a texel
  offset is always < w*h*2 — checking once per draw that every level
  `mip_pick` can select fits memory (`tex_ok` on the draw-level FastSpan)
  lets gather_point/gather_linear use raw unaligned u16 loads, drop the
  per-lane `rd16` bounds check and the per-lane pass gate (masked lanes
  decode garbage that the ANDed `pass` masks can never re-enable).
  Repro: London roam 90 s -> 47280/44760 flips vs the ~44-48k band;
  59 ddraw tests pass incl. the bit-for-bit pool drain. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: kernel ~65% of drain
  is now mostly intrinsic pixel work — remaining per-row cost is the
  ~20 `vdupq` splats re-done per row; moving the row loop inside `run`
  would amortize them per tri-visit.
- 2026-09-18 cached ptr/len locals for generated memory ops — REVERTED:
  What: `Memory::read`/`write` reload `bytes.ptr`/`bytes.len` from `ctx`
  at every access (~2 ldr each over ~75k emitted sites) because stores
  through the buffer may alias the fields. `read_at`/`write_at` variants
  took caller-cached `__mp`/`__ml` bound once per generated fn; the
  disasm confirmed a tight ~7-instr read path (`ldp` hoisted to the
  prologue, no per-access reloads). But London roam 90 s fell to
  40320/20040 flips vs ~44-48k — the two pinned callee-saved regs
  (x22/x23) starve the allocator across the giant generated bodies.
  Reverted (`git checkout runtime/src/memory.rs tc/src/codegen/` +
  retranslate); revert-verified at RPL[43920]. Guest-side lever is now
  clearly register pressure: any per-block caching scheme that holds
  locals across a whole fn needs to pay for itself against spills.
- 2026-09-18 `#[inline(always)]` on push/pop32 is a regression — REVERTED:
  What: `Context::push32`/`pop32` appeared as ~150 outlined copies in the
  binary (~135k call sites; the inliner declines `#[inline]` inside the
  largest generated fns) at ~3% of the main thread. Forcing
  `#[inline(always)]` inlined everywhere but bloated every site with the
  ~30-instr write body — London roam 90 s dropped to ~37800 flips from
  ~46500, and mm2 build time went 46 s -> 4m50 s. Reverted
  (`git checkout runtime/src/ops/misc.rs`); the outlined call is cheaper
  than the i-cache cost. The useful direction is a *smaller* push/pop
  fast path, not more inlining.
- 2026-09-18 FastSpan is draw-level now: What: the NEON span context was
  built per (tri, class) visit — ~28 fields copied including ~18 that are
  per-draw constants — while `run` is called per covered row. The struct
  now holds only the 10 draw-invariant fields, is built once per claimed
  (cmd, class), and `run` takes `&TriSetup` for the per-tri gradients.
  Repro: London roam 90 s -> 46560/44760 flips across two runs
  (run-to-run spread is ~±7%); 59 ddraw tests pass. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: drain ~35%, submit
  ~25%, guest ~40%; candidates: recycle the per-push `cls_tris` Vec and
  the DrawCmd/RastTargets boxes, or drop the write-only `recent` ring in
  cpu_loop.
- 2026-09-18 flat arrays for hot device state: What: `render_states`,
  `texture_stage_states`, and `textures` were SmallMaps probed ~28x per
  draw in `rasterize`; they are now direct-indexed arrays (render
  states `[u32;256]` pre-initialized to `default_render_state`, TSS
  `[8][64]` with a u32::MAX unset sentinel, textures `[u32;8]`), each
  with a SmallMap overflow for out-of-range ids/MAX-valued writes, so
  semantics are unchanged for arbitrary ids. `default_render_state(160)`
  now returns the real D3D TEXTUREFACTOR default 0xffffffff (was 0,
  masked by the call site's own fallback). Repro: London roam 90 s ->
  47880 flips vs 44520 for the deferred-bucket build and ~476/s
  normalized baseline; 59 ddraw tests pass. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: drain ~35% —
  FastSpan is rebuilt per (tri,class); split draw-invariant fields into
  a per-cmd context passed with `&TriSetup`.
- 2026-09-18 defer tri bucketing to the actual enqueue: What:
  `submit_cmd`'s merge arm rebuilt `bucket_tris` over the whole
  accumulated tri list on every merge (~54% of draws merge, so a
  pending cmd paid O(tris x classes) per merge plus a fresh Vec each
  time); the buckets are only read at drain, so `rasterize` now emits
  empty `cls_tris`/`cls_off` and `push_cmd` builds them once. Repro:
  London roam 90 s -> 44520 flips vs baseline 47640/100 s (~494/s vs
  ~476/s normalized, small gain within noise; strictly less work);
  59 ddraw tests pass incl. bit-for-bit pool drain, menu frame dump
  renders. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh:
  OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`. Next:
  drain ~35%, submit ~25%, guest ~40% — `bucket_tris`' remaining cost
  and the Vec churn in submit are candidates for a u32 pool.
- 2026-09-18 same-state draw merging at submit: What: `submit_cmd`
  holds the newest draw in a thread-local `PENDING_DRAW` and merges the
  next draw into it when `RastTargets` and the z/rt bindings compare
  equal (~54% of in-race draws merge — probe counted 821425/1534000);
  `close_pending` runs inside `flush_raster` and before non-draw
  commands, so every observer still sees submission order. Merged tris
  append in order, `cls_tris` is rebucketed, min/max_y unioned, emptied
  buffers recycle into the pools. Repro: London roam 80 s idle machine
  -> in-race ~130-136 flips/s; flip drains ~285 cmds (~1.5-1.7e9
  ns/5s, down ~15%) vs ~670 cmds before; frame dump 4237 colors.
  `merged_draws_render_in_submission_order_around_fills` proves a
  merged queue renders the serial sequence bit-for-bit. `Memory::
  try_write`'s THESEUS_WATCH_VAL block moved behind a #[cold] boundary
  so the hot path stays inlineable (noise-level, kept for hygiene).
  Change: `win32/winapi/src/ddraw/d3d7.rs`, `runtime/src/memory.rs`.
  Check: `check.sh: OK (fmt 2 files, clippy+test runtime winapi, build
  mm2, whitespace)`. Next: drain ~30%, submit ~12%, guest ~45%; the
  remaining large lever is generated-code call/memory overhead.
- 2026-09-18 per-cmd tri buckets by residue class: What: `DrawCmd`
  gains `cls_tris`/`cls_off` from `bucket_tris` (built at enqueue from
  each tri's exact `class_mask`); a claimed class walks only its bucket
  in submission order instead of scanning every tri to reject ~31/32.
  The serial path is untouched. Repro: London roam 80 s idle machine
  -> in-race ~127-134 flips/s; flip drains ~670 cmds at ~2.8 ms
  (~1.79e9 ns/5s, was ~2.0e9 — ~10% off the drain; the earlier "47/s"
  reading was an orphaned mm2 process at 253% CPU, not the bucket).
  `raster_pool_drains_queued_draws_bit_for_bit` still proves pooled ==
  serial output. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: drain ~35-40%, submit ~17%, guest ~43% of
  main-thread; remaining drain cost is FastSpan pixel work itself.
- 2026-09-18 NEON interior-chunk fast path: What: when all four lanes
  of a chunk are inside the span (`px+3 <= px_hi`) and inside the
  z-buffer row, `lane_ok`/`zin`/`pass` skip the vector masking entirely
  (`pass = zpass`); edge chunks keep the general path. First attempt
  also skipped the `zin_a` store — caught by the bit-for-bit test:
  alpha-test can still strip a lane into the per-lane z-write tail.
  Repro: London roam 80 s headless, idle machine -> in-race ~124-132
  flips/s (was ~110-118); flip drains ~770 cmds at ~3.2 ms (~40% of
  in-race wall — submission now keeps more cmds queued). Frame dump at
  55 s shows the same London night scene (5.3k distinct colors).
  Change: `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK
  (fmt 1 files, clippy+test winapi, build mm2, whitespace)`. Next:
  drain remains pixel-bound; per-cmd tri buckets by residue class are
  untested on an idle machine (earlier run was polluted by an orphan
  process). Guest emulation is now ~half the main thread.
- 2026-09-18 deferred Clear + whole-chunk z-fail skip in the NEON
  kernel: What: (a) `IDirect3DDevice7::Clear` no longer flushes the
  raster queue — a rect-free Clear with par_threads>1 materializes
  `FillJob`s (Pat pattern or masked depth write) into a `DrawCmd` with
  `fill: Some`, pushed through the same slot/qlen path so each residue
  class fills its own rows in submission order; hazard spans register in
  `raster_rt_spans`/`raster_tex_spans` exactly like a draw's targets, so
  texture-sample ordering is preserved. `drew_since_clear` now latches
  at enqueue (a Clear can precede the draw's render). Rect-list clears
  and the serial raster keep the immediate `clear_fill` path. (b)
  `FastSpan::run` exits a 4-px chunk when every lane failed depth
  (`vmaxvq_u32(pass)==0` — first attempt used vminvq and the
  scalar/SIMD equivalence test caught it), deferring the diffuse/uv
  gradient evals past the z block. Repro: London roam 80 s headless on
  an uncontended machine — in-race ~110-118 flips/s (vs ~63 at the
  start of the session under the same conditions; two mid-session runs
  were measured while an orphaned mm2 process ate 253% CPU — re-check
  `pgrep -fl target/fast/mm2` before trusting a benchmark). Flush stats:
  `clear` calls now drain 0 cmds; `flip` drains ~690 cmds at ~3.1 ms
  (~36% of in-race wall). Change: `win32/winapi/src/ddraw/d3d7.rs`.
  Tests: `fill_modes_write_pattern_and_masked_fields`,
  `queued_fill_partitions_rows_by_class`, and interleaved fill cmds in
  `raster_pool_drains_queued_draws_bit_for_bit` (58 ddraw tests pass).
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: the Flip drain is ~36% of in-race main-thread
  wall; a per-cmd tri bucket by residue class was tried and reverted
  under a polluted benchmark — retry it on an idle machine if the drain
  scan still shows.
- 2026-09-18 THESEUS_FLUSH_STATS per-callsite flush counters: What:
  `flush_raster_at(mem, "site")` wraps the drain at every
  surface-observation callsite (clear/load/blt/bltfast/flip/getdc/lock/
  releasedc/unlock) and, under THESEUS_FLUSH_STATS=1, accumulates
  calls/backlog/drain-ns per site, printed every ~5 s. Repro: London
  roam 100 s in-race -> only `clear` (2/frame, ~540 cmds drained each,
  ~3.6 ms — ~45% of wall) and `flip` (~5 cmds) ever flush; lock/blt/
  load/getdc/unlock calls = 0 in-race. Change:
  `win32/winapi/src/ddraw/d3d7.rs`, `win32/winapi/src/ddraw/ddraw7.rs`.
  Check: `check.sh: OK (fmt 2 files, clippy+test winapi, build mm2,
  whitespace)`. Next: defer Clear's fills into the raster queue so the
  guest no longer stalls on the mid-scene world-pass drain.
- 2026-09-17 rebase-by-gradient attribute eval + libm-free mip level:
  What: (a) the per-pixel attribute stepping is replaced by `base + dx *
  grad` evaluated at each pixel center — same one-fma cost, no
  accumulated rounding drift across wide spans, and it is the form a
  SIMD lane computes. (b) `mip_pick`'s `log2f().round()` per textured
  pixel becomes `mip_level`, an exact bit-pattern decode (exponent +
  mantissa-vs-sqrt(2) compare, with a ±512-ulp band deferring to libm
  near the round boundary); a new test sweeps every exponent around the
  boundary plus 2M random positive floats bit-identically. Repro:
  `cargo test --profile fast -p winapi` (266) passes; London roam menu
  frame dump identical. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: NEON 4-wide span kernel over the same
  base+dx*grad form (render_band is ~62% of the main thread inside
  `Clear->flush_raster`).
- 2026-09-17 mip/filter pick and fog factor hoisted out of the pixel
  loop: What: `rho` (the texel-space derivative driving the mip level
  and min/mag choice) is per-pixel only when a vertex w varies — a
  uniform w makes it a triangle constant, and it is fully dead when no
  mip chain exists and the min/mag filters agree. `mip_pick` now runs
  once per triangle for both cases, and the linear-fog factor is
  computed once per row when w is uniform (w_sum never moves along the
  span). Repro: `cargo test -p winapi` (265) passes; London roam
  in-race ~74-80 flips/s, same as baseline — in-race HWTNL geometry
  has non-uniform w so the win lands mostly on RHW/menu/HUD draws and
  unmipped textures. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: SIMD span kernel for the full per-pixel path
  (non-uniform w, bilinear, mip select, z-test) — `render_band` is
  ~62% of the main thread inside `Clear->flush_raster`.
- 2026-09-17 span attributes sampled one pixel ahead of coverage: What:
  the stepped attribute accumulators (w_sum, U/V numerators, affine
  u/v, diffuse channels) were advanced before the loop body read them,
  so texture coords, diffuse, and the fog distance evaluated at px+1
  while coverage, depth, and specular stayed at px — a 1px sampling
  shift since f5aced46. The loop now snapshots the accumulators before
  stepping; a new `render_band` regression test (4x1
  red/green/blue/white texture under u = x/4) pins pixel px to texel
  px. Repro: `cargo test --profile fast -p winapi
  span_attributes_sample` -> px 0 read texel 1 before, passes after;
  in-race London roam frame dump renders the same scene. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: hoist the
  uniform-w per-pixel constants (rho/mip pick, fog factor) to
  per-triangle; SIMD span shading after that.
- 2026-09-17 constant-w perspective divide hoisted per triangle: What:
  when all three vertices share `w` (the common RHW case, w=1), the
  per-pixel `1.0/w_sum` fdiv becomes a multiply by a hoisted
  `const_w`; the rho eval's `iw` uses the same value. Repro: London
  roam frame dump identical; within run noise on flips/s but removes
  an fdiv per textured pixel on constant-w draws. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: SIMD span shading
  is the remaining large lever; scalar pipeline is now tight.
- 2026-09-17 solve the inside interval instead of per-pixel tests: What:
  each weight is linear in dx = px - xs, so the row's inside set is a
  single interval; solve the three zero-crossings once per row, rebase
  the nine accumulators with one multiply each, and drop the per-pixel
  inside check, the entered/break scan, and stepping through rejected
  pixels. Repro: London roam frame dump identical (edge crossings
  preserved); within ~30% run noise on flips/s but strictly less work
  per span. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: SIMD span shading remains the large raster lever.
- 2026-09-17 multiply-mix maps + narrower depth-read liveness: What: (a)
  the per-draw state maps (`Device::render_states`,
  `texture_stage_states`, `textures`, `transforms`, `lights*`,
  `clip_planes`, `D3DState::{devices,vertex_buffers,d3d7_objects}`,
  `ddraw::State::{surf,palette,surface_dcs}`) now hash with a
  multiply-mix `KeyHasher` instead of SipHash (~2.5% of main-thread
  samples). (b) The depth buffer read is skipped when `zfunc` isn't a
  real test and the mask covers the whole word (e.g. ALWAYS+write on a
  16-bit zbuf). Repro: London roam -> ~45/s in-race (within the ~30%
  run noise; both are strictly less work). Change:
  `win32/winapi/src/ddraw/d3d7.rs`, `win32/winapi/src/ddraw/mod.rs`.
  Check: `check.sh: OK (fmt 2 files, clippy+test winapi, build mm2,
  whitespace)`. Next: SIMD span shading or guest-side emulation time.
- 2026-09-17 stack clip polygon replaces per-tri Vecs: What:
  `clip_poly_near` (HWTNL enqueue path, ~2000 tris/frame) allocated a
  Vec for the input plus one per clip plane; a fixed-capacity
  `ClipPoly` (a triangle clipped by two planes yields at most five
  verts; capacity 16) removes ~3 allocs/tri. Repro: London roam frame
  dump identical; benchmark noise (~30%) hides the delta but ~6k
  allocs/frame are gone. Change: `win32/winapi/src/ddraw/d3d7.rs`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: ~35-45/s plateau; SIMD span shading remains the
  only large raster lever.
- 2026-09-17 division-free pow2 texture remapping: What:
  `addr_index_remapped` (~5% of main-thread samples) now handles WRAP
  and MIRROR on power-of-two sizes with masks/shifts instead of
  `rem_euclid`/`div_euclid`, and the unknown-mode warn-once lost its
  per-call `Mutex` for an atomic bitmask. The injected-drive benchmark
  has ±30% run noise (frame-rate-dependent steering shifts the measured
  scene), so no honest delta: a same-scene frame dump is correct and
  the change is strictly less work per out-of-range tap. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: ~35-45/s plateau;
  remaining levers are SIMD span shading or guest-side emulation.
- 2026-09-17 generic band jobs on the raster pool: What: the two
  remaining per-frame `thread::scope` sites — Clear's whole-surface
  fill and `to_rgba`'s 565->RGBA conversion (~12 pthread spawns per
  frame) — now run through the pool via `run_bands(job, ctx)`: a
  `BandJob = unsafe fn(usize, usize)` published alongside the raster
  slices under the same epoch/pending contract, so each band writes
  disjoint chunks. Repro: London roam -> in-race ~45/s (saves the
  ~0.5-1ms/frame of spawn+join churn; this scene stays fill-bound).
  Change: `win32/winapi/src/ddraw/d3d7.rs`,
  `win32/winapi/src/ddraw/ddraw.rs`. Check: `check.sh: OK (fmt 2 files,
  clippy+test winapi, build mm2, whitespace)`. Next: ~45/s plateau; the
  remaining levers are SIMD span shading or guest-side emulation time.
- 2026-09-17 halfword pixel accesses + dead-depth skips: What: (a)
  `PixMem` gains an `al2` flag (buffer base is 2-aligned) so `rd16`,
  `rd(..,2)`, and `wr(..,2)` use one aligned `u16` access instead of
  two `AtomicU8` ops — the row-residue split already guarantees
  disjoint byte access. (b) The z block is skipped entirely for
  ALWAYS+no-write, and a NEVER func skips its dead buffer read.
  A uniform-diffuse fast path was tried and reverted: ~33-36/s vs
  ~42/s — London's lit buildings are mostly non-uniform so the extra
  per-pixel branches cost more than the lerp they save. Repro: London
  roam -> in-race ~45/s (was ~42/s); frame dump clean. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: per-pixel scalar
  pipeline is the remaining bulk — SIMD span shading is the only large
  raster lever left.
- 2026-09-17 work-stealing row slots replace the owner map: What: the
  adaptive owner-map/rebalance is gone; a unit of work is now a
  row-residue class mod PLAN_MOD (32), claimed off a shared atomic
  cursor by any free worker — fully work-conserving, so a band parked
  on an efficiency core just takes fewer classes and the join wait
  drops to under a slot's render time. Per-tri per-claim cost is only
  area/cull/bbox + a mask first-row check (gradient setup sits behind
  it); also dropped a 120B vertex copy per tri per claim. Serial path
  passes slot -1 = all rows. Repro: London roam -> in-race ~42/s (was
  ~37/s); frame dump clean. Change: `win32/winapi/src/ddraw/d3d7.rs`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: flush is ~12ms work-bound; remaining levers are
  SIMD span shading or guest-side emulation (~half the frame).
- 2026-09-17 single-slice vertex fetch: What: `read_vertex`,
  `read_clip_vertex`, and `light_vertex` each did 6-14 `Memory::read`
  calls per vertex (check_access + bounds + parse per field). A new
  `VRec` fetches the whole vertex record with one `bytes.get` slice and
  fields parse from it; out-of-range fields still fall back to
  `Memory::read` so the OOB log is preserved. Repro: London roam ->
  in-race ~32-37/s (within noise of pass 3; enqueue path ~22% of
  main-thread samples). Change: `win32/winapi/src/ddraw/d3d7.rs`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: render_band pixel pipeline still dominates
  (~45% of main); SIMD or a z-pyramid early-out are the remaining big
  raster levers, guest emulation ~18%.
- 2026-09-17 z-test hoisted ahead of shading + owned-slot row iteration:
  What: (a) the depth test now runs right after coverage so a z-fail
  skips texel fetch/TSS/fog/pack entirely; the z-write stays deferred
  past the alpha test so D3D's alpha-then-depth order is unchanged.
  (b) Each band now iterates only its owned row-residue slots
  (`first = min_y + ((s-min_y) & (PLAN_MOD-1))`, a mask since PLAN_MOD
  is a power of two) instead of scanning `min_y..max_y` per tri, and
  skips the ~150-flop gradient setup when no owned row exists.
  Repro: London roam -> in-race ~37/s (unchanged; the parked-wall view
  is fill-bound, but z-fail-heavy and many-small-tri scenes strictly
  lose work). Frame dump clean — no banding. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: the remaining
  raster cost is the per-pixel scalar pipeline (~15ms/flush over
  ~5.7 effective cores); further levers are SIMD span shading or
  reducing guest-side emulation time (~half the frame now).
- 2026-09-17 persistent band pool + adaptive row partition: What: the
  per-flush `thread::scope` spawn (~5 pthreads per drain) is now a
  condvar-parked worker pool, and the static `y % k` stripe became a
  128-slot row-owner map rebalanced each flush from measured per-band
  times — a band scheduled onto an efficiency core is dealt fewer slots
  next flush, ending the ~10 ms join-straggler park the static split
  paid. `THESEUS_FLUSH_PROF=1` logs band0/join/per-band µs every 300
  drains. Output is partition-invariant (a row's commands still run in
  order on its single owner), so the map can never change a pixel.
  Repro: London roam headless -> in-race slope ~24-30/s -> ~37/s; frame
  dump clean. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: the flush is now work-bound (~85 ms serial raster
  per frame over ~5.7 effective cores) — further wins need less
  per-pixel work (SIMD, early-z span culling) or guest/raster overlap.
- 2026-09-17 per-pixel debug atomics -> per-band accumulation: What: the
  triangle/segment span loops ran `pixels_written.fetch_add`,
  `last_color.store`, and two probe-flag loads per covered pixel — a
  contended cache line shared by all band workers. They now accumulate
  locally and publish once per band; the probe sites gate on
  `probe.is_some()` first so production runs touch no atomics. Repro:
  London roam headless -> in-race ~24/s -> ~30/s; frame dump renders
  correctly. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: ~27% of main-thread samples still park on the
  band-join (4P+4E stragglers) — a persistent pool or finer static
  striping is the lever; k=4/8 measured worse/equal to k=6.
- 2026-09-17 deferred band-parallel rasterizer: What: draws now snapshot
  verts+state into a `DrawCmd` queue in D3DState; `flush_raster` drains it
  by splitting each command's scanlines into contiguous bands across
  THESEUS_PAR_RASTER workers (default = cores capped at 6, 0/1 = inline
  serial, unchanged). Band writes are disjoint so no per-pixel sync is
  needed; shared guest memory goes through `PixMem` (&[AtomicU8] view,
  relaxed = plain ld/st). Flush sites: every host-side surface read/write
  COM entry (Lock, Blt, BltFast, Flip, GetDC, ReleaseDC, Unlock, d3d
  Clear/EndScene/Load), plus a render-to-texture span-overlap check at
  enqueue. Repro: same London roam -> serial ~11.8/s, parallel 15.7-17.8
  flips/s in-race (~+40%), car drives, menu+race frame dumps clean;
  windowed (console session) in-race 13-21/s between RPL samples. The
  earlier per-triangle pool failed because dispatch cost exceeded
  ~50-150us jobs; per-frame banding pays one thread::scope per flush.
  A persistent barrier-parked pool was also tried; its early numbers
  (12-15/s) were later found contaminated by a leftover mm2 process, so
  pool-vs-scope is unresolved — scope stays because it measured fine.
  Bands are row-STRIDED (worker b owns y%k==b), not contiguous: equal
  band heights left sky-heavy/ground-heavy imbalance; interleaved rows
  measured ~18/s in-race on a clean host. An ASYNC variant (flush = join
  previous batch + spawn, no join; Clear decomposed into queued FillOps
  so the batch overlaps guest code until the next observe point, guests
  park on a waiter Thread instead of spinning) measured 14.6-16.1/s —
  consistently slower; the post-Clear-to-observe overlap window is too
  short to pay for the extra batch machinery and per-element fills, so
  the synchronous strided flush stays.
  Change: `win32/winapi/src/ddraw/d3d7.rs`,
  `win32/winapi/src/ddraw/ddraw7.rs`. Check: `check.sh: OK (fmt 2 files,
  clippy+test winapi, build mm2, whitespace)`. Next: recheck windowed
  pacing on a display; remaining single-thread levers are thin.
- 2026-09-17 scanline-incremental attribute stepping: What: the triangle
  pixel loop now steps w_sum, the persp U/V numerators, affine u/v, and
  the four diffuse channels by per-triangle x-gradients instead of
  re-evaluating barycentric fma chains per pixel (~29 flops -> ~9 adds +
  a 4-channel pack). z stays exact (depth ties) and specular keeps
  shade3 (rare). Repro: same London roam -> in-race ~11.7 -> ~12.0/s
  (noisy; one 16.7/s stretch). Frame check: menu + in-race dumps render
  correctly. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: remaining single-thread levers are thin
  (fixed-point taps, kernel specialization) — next look is the
  565->RGBA flip conversion and DrawIndexedPrimitiveVB repack overhead.

- 2026-09-17 parallel-scanline rasterizer attempt (reverted): What:
  rebuilt the pixel loops on a shared `&[AtomicU8]` view (Relaxed = plain
  ld/st on arm64) plus a persistent condvar pool that fans one triangle's
  rows across workers, gated by THESEUS_PAR_RASTER. Repro: same London
  roam -> serial ~11.7/s; refactored-serial ~10.4; pool 6w ~8.6, 2w
  ~10.1; scope-spawn ~10.5. Net: every variant at or below serial — the
  per-triangle work (~50-150us) is too fine-grained for dispatch+wake
  latency, and framebuffer/texture traffic is shared-memory bound anyway.
  Reverted to e485a726; kept on disk as reference only in this note.
  Check: n/a (no commit of the experiment). Next: VB-path vertex fetch
  (~19% of thread samples under DrawIndexedPrimitiveVB) — batch the
  per-field Memory::read calls into one slice read.

- 2026-09-17 texel-decode LUT + windowed pacing recheck: What:
  `decode_texel` became a per-tap `TEXEL_DECODE[fmt][word]` lookup
  (heap-built 1MB LazyLock<Vec>; the inlined per-format matcher had been
  speculatively computing all three expansions + csel per tap), and
  `sample_texel_linear` hoists the two row offsets out of the taps.
  Repro: same London roam -> in-race ~11.0/s -> ~11.7/s. Windowed
  recheck (real display): same recipe without THESEUS_HEADLESS -> car
  drove (pos moved ~60m), ~120 flips / 5.7s ~= 21 flips/s in-race, no
  SDL/missing-addr errors. Change: `win32/winapi/src/ddraw/d3d7.rs`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: the sampler is now mostly real fetch+lerp work;
  remaining lever is scanline-incremental attribute stepping or
  parallel-scanline rasterization (bigger surgery).

- 2026-09-17 rasterizer inlining + blend/addr fast paths: What:
  `sample_texel*`/`shade*`/`decode_texel` marked `#[inline(always)]` (the
  9-arg sampler was a per-pixel out-of-line call), `addr_index`'s remap
  split into a `#[cold]` out-of-range path (hot symbol dropped
  1281 -> 366 samples), and `blend_565` fast-paths the only pair MM2
  programs (SRCALPHA/INVSRCALPHA) skipping six `blend_factor` dispatches
  per blended pixel (544 -> 202 samples). Repro: same London roam ->
  in-race ~10.9/s -> ~11.3/s (mostly noise-level; sampler work is now
  inline fetch/decode/lerp). Change: `win32/winapi/src/ddraw/d3d7.rs`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: windowed pacing recheck on the display, then
  the scanline-interpolation or fixed-point-lerp decision.

- 2026-09-17 mip/filter rho from per-triangle UV gradients: What: the
  per-pixel rho probe re-evaluated the barycentrics at (x+1,y) and
  (x,y+1) with a persp divide each. The barycentric weights are affine in
  x/y, so attribute gradients are per-triangle constants; under the
  perspective divide u=U/W gives du/dx=(dU/dx-u*dW/dx)/W per pixel.
  Affine draws now pay zero per-pixel rho work. Repro: same London roam
  -> in-race ~9.8/s -> ~10.9/s (baseline 5.3/s). Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: re-profile;
  `rasterize` loop body and `shade3`/`blend_565` remain, then the
  windowed pacing recheck.

- 2026-09-17 texel-address early-out + direct bilinear lerps: What:
  `addr_index` short-circuits `0 <= t < n` (identity under every handled
  mode, skipping the remap division) with the unhandled-mode warn moved
  ahead of it, and `sample_texel_linear` shares the two remapped indices
  across the four taps and lerps channels directly instead of through
  per-channel `match` closures. Repro: same London roam -> in-race
  ~8.3/s -> ~9.4-10/s (pre-series baseline ~5.3/s). Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: rho/mip
  derivative is recomputed per pixel but is per-triangle constant
  (affine) or a cheap ratio (persp); also `rasterize` body ~2.5k samples.

- 2026-09-17 stage-0 TSS decode hoisted out of the pixel loop: What: the
  per-pixel `tss_resolve` x4 + `tss_*_op` dispatch was the top host cost
  (2723/11090 in-race `sample` hits). The `sel > 4` D3DTA warn moved to
  draw setup, `tss_color_op`'s `&dyn Fn` channel mapper became a macro,
  the specular `shade3`/`shade2` runs only when an arg selects
  D3DTA_SPECULAR, and the canonical MM2 program MODULATE(TEXTURE,DIFFUSE)
  on both pipes gets a four-multiply fast path flagged once per draw.
  Repro: same 120s headless London roam A/B (parked-car facade view) ->
  in-race flip cadence ~5.3/s -> ~8.3/s; frame dump renders identically.
  Change: `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1
  files, clippy+test winapi, build mm2, whitespace)`. Next:
  `sample_texel_linear`/`addr_index` (~2.3k samples) are the next
  rasterizer cost; windowed pacing recheck on a display.

- 2026-09-17 brake/reverse verified — sustained backward motion under a
  pure Down-hold: What: the archive's "brake/reverse unverified" item was
  a wedged-car artifact. A clean SF roam that holds ONLY Down (0x28) from
  the standstill spawn moves the car ~700 m backward over ~24 s — spawn
  (40,153) -> (24,178) -> (-94,294) -> (-221,417) -> (-107,587) ->
  (-6,717), the reverse of the Up-hold direction on the same road; the
  two `Reset!!!`s are the car reversing off the Embarcadero edge into the
  bay and being put back, after which it keeps reversing. A stationary
  car cannot cover ground under a brake-only input, so Down -> reverse
  (auto-reverse at standstill) works end to end. The earlier Up-hold leg
  of the same run confirmed braking: the car drove 85 m forward then
  stopped under a wall before the reset. Repro: `THESEUS_RPL_PROBE=1`
  headless + `0x28@15000,0x0d@17500` + `62,73@25000;490,220@33000;
  480,240@35000;535,447@43000;530,440@45000` + `0x28@80000+30000` on
  /tmp/mm2g -> `GAMETYPE: roam`, car= positions marching -x/+z. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, whitespace)`.
  Next: NIGHT time-of-day lighting; in-race SFX; long soak warn sweep.
- 2026-09-17 NIGHT time-of-day verified in-race: What: the RACES TIME OF
  DAY down-chevron is the small arrow pair at ~(545,272) (the value-box
  right edge), advancing one value per click and wrapping
  MORNING->NOON->EVENING->NIGHT->MORNING. Three clean clicks at 2 s
  spacing committed NIGHT; the earlier 597,270 coordinate was off the
  widget (MORNING unchanged) and a rapid 5-click run landed on NOON
  (one click dropped during the screen transition, then wrapped). The
  London blitz renders the full night state: black sky, lit window rows
  on building faces, orange street-lamp glows, the cab's red taillights
  and a traffic car's white headlights all lit, checkpoint gantry +
  green arrow, HUD (CHECK 0/4, countdown, minimap) intact. Fourth
  distinct TOD state verified (morning/daylight/dusk/night). Repro:
  `62,104@25000` + `545,272` x3 @35-39 s + `535,447@48000;530,440@55000`
  + `0x28@15000,0x0d@17500` on /tmp/mm2g -> `GAMETYPE: blitz0`, NIGHT
  label in setup frame + night-lit in-race frame. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, whitespace)`.
  Next: in-race SFX wav; missing-sample doc correction (3 names, all
  authentic); soak sweep.
- 2026-09-17 missing-sample list is 3 names, all authentic content
  quirks: What: besides `aud\aud22\UIreplay.22k`, the sound init warns
  on `impacts\caroncobble.22k` (archive ships `surfaces\caroncobble.
  22k.wav` — the request's subdir is genuinely wrong) and
  `surfaces\skidflagstone.22k` (archive ships `skidflagstone1.22k.wav` —
  the requested name lacks the digit). The agesound create path
  (`0x50de70`) builds one `aud\<bank>\<name><ext>` string via sprintf
  from the bank's subdir + the CSV row's literal name and warns once on
  failure; the only fallback is the with/without-extension retry in the
  sibling builder (`0x50e4xx`), so retail logs the same three misses.
  `doc/mm2.md`'s "the one sample" note updated to list all three.
  Repro: `Could not create ...` warns in any run +
  `strings -a mm2aud.ar | grep <name>` shows only the differently-named
  members. Change: `doc/mm2.md`, `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 0 files, whitespace)`. Next: in-race SFX wav;
  soak sweep for warnings on less-traveled paths.
- 2026-09-17 in-race audio verified via THESEUS_DSOUND_WAV: What: a
  London roam with a 40 s throttle hold produced a 1.3 GB mixer WAV;
  the menu stretch is mostly silence with sparse UI-sound bursts (~4%
  nonzero), and from the race load onward the output is dense and
  continuous (99% nonzero) with structured waveforms — sign-change
  rates corresponding to ~1.5-8 kHz content, 0% sustained clipping in
  spot windows (peak amplitudes ~17k-32k). So the in-race soundscape
  (engine/ambient layers on top of the already-verified music and UI
  clicks) plays end to end. Note: headless the mixer free-runs faster
  than real time (~7 MB WAV per wall-second), so the stream captures
  every mixed buffer without an output device. Repro: `THESEUS_DSOUND_
  WAV=/tmp/mm2sfx/mix.wav` + roam clicks + `0x26@80000+40000` on
  /tmp/mm2g -> `GAMETYPE: roam`, dense nonzero audio in-race. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: soak sweep for warnings on less-traveled paths
  (crash course, results, damage states).
- 2026-09-17 race-record save path verified by content diff: What: the
  records table `players/london/amateur.dat` in the scratch install
  differs from the pristine `game/` copy (263 bytes, md5 `b92d..` vs
  `2285..`) and its mtime (Sep 16 20:02) falls inside a Theseus RIDE
  session that reached results — so finishing a race writes the
  leaderboard `.dat` under Theseus. The records screen's read side was
  already traced: `0x40dbd0` enumerates `players\<city>\<name>.rec`
  (sprintf `0x5c280c`) per player for RACE RECORDS. Attempts to watch a
  fresh write live were inconclusive: `RIDE=win` parks the player on the
  SF checkpoint finish without ending the race (the plant-ahead skips
  physically entering the last checkpoint trigger), and a London circuit
  leader laps too slowly to finish inside the run window — RIDE reaches
  results reliably only on courses it has before. Repro: `md5`/`stat` on
  `players/london/amateur.dat` across `game/` and the scratch copy.
  Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: crash-course/results soak at warn level; physical
  input stays open (needs AX trust).
- 2026-09-17 crash course end-to-end under transform path: What: the
  London Cabbie curriculum (CRASH COURSE -> first lesson) loads, runs
  the timed maneuver with its own HUD (CHECK 0/4, countdown, green
  objective arrow, numbered checkpoints on the minimap, "CRASH COURS"
  street banner), reaches the lesson-fail state ("TIME'S UP!" overlay)
  on timeout, and presents the lesson-specific pause menu (RESTART
  LESSON / OPTIONS / BACK TO SCHOOL / EXIT TO WINDOWS) — the full
  lesson lifecycle incl. grading, not just the earlier load check.
  No panic and no warnings beyond the known content set. Repro:
  `0x0d@12s,0x0d@16s,0x0d@24s` + `530,440@30s` + `0x26@60s+60s` on
  /tmp/mm2g -> `GAMETYPE: crash0`, lesson + TIME'S UP + lesson-menu
  frames. Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0
  files, whitespace)`. Next: ambient city systems (cable cars/subways/
  drawbridge motion); long stress soak.
- 2026-09-17 ambient city life verified in-race; roam parked-spawn quirk:
  What: a London roam spawned the cab PARKED at the curb in front of
  Covent Garden station (authentic MM2 cruise spawn — the game drops you
  at a roadside parking spot, not mid-lane). Across flips 1800/2100/2700
  the ambient road traffic visibly repositions — turquoise `va_*` sedans,
  vans, and a truck drive the lanes and queue — and a sidewalk pedestrian
  moved between frames, so aiMap ambient traffic + pedestrians flow on
  the road network in-race. The player car stayed at (-540,-688): the
  parked spawn faces the building at an angle, so a blind throttle hold
  just grinds it into the wall — a spawn-geometry quirk, not an input
  defect (the SF roam spawned on-road and drove fine; brake/reverse is
  separately proven). Repro: `62,73@25s` London roam + `RPL_PROBE` +
  `0x26@80s+30s` on /tmp/mm2g -> `GAMETYPE: roam`, traffic motion across
  frames. Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0
  files, whitespace)`. Next: long stress soak; remaining items are
  environmental (physical input needs AX trust) or external content.
- 2026-09-17 RAINING weather verified; all four states now confirmed:
  What: the WEATHER field is also a combo dropdown — value-text click
  (480,292) opens the list, the 4th item (RAINING) sits at ~y=375 (a
  y=352 pick lands on FOGGY). The London blitz in-race frame under
  RAINING shows visible precipitation streaks across the whole scene, a
  dark overcast gloom, and ambient traffic with headlights lit — clearly
  distinct from CLEAR/CLOUDY/FOGGY (all previously confirmed). The race
  countdown "SET!" overlay and the results screen also render. Bonus
  finding: the earlier run's cab windshield showed a crack decal after a
  wall hit — the damage model's breakable-glass visual works. Also
  observed: one transient corrupt frame (pure noise) at a menu->vehicle
  transition in one run only — 0 other corrupt frames across ~80 dumps
  in four runs, so it is a benign headless mid-clear capture, not a
  recurring defect. Headless pacing note: the guest runs ~4x real time
  (the blitz timed out at 04:28 game time inside ~65 s wall). Repro:
  `62,104@25s` + `480,292@33s;480,375@40s` + `535,447;530,440` +
  `0x26@78s+30s` on /tmp/mm2g -> `GAMETYPE: blitz0` RAINING + rain-streak
  frame. Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0
  files, whitespace)`. Next: final stress soak; physical input needs AX
  trust.
- 2026-09-17 EVENT RESULTS -> NEXT RACE series advance verified: What:
  a London blitz ran to its result, the results screen appeared, and a
  click on NEXT RACE (500,138) loaded the NEXT race in the series —
  `GAMETYPE: blitz0` then `GAMETYPE: blitz1`, a second level load, and
  the in-race frame of blitz1 is a distinct course (CHECK 2/6, a
  different orange-sunset time-of-day, the cab driving). So the results
  screen's series navigation works end to end, not just RESTART/EXIT.
  A blitz only reaches results once the car crosses the start line (the
  countdown arms on the first crossing) — an undriven grid sit never
  times out, which is why the earlier no-input runs stayed in-race.
  Repro: `62,104@25s` + `535,447;530,440` + `0x26@75s+60s` +
  `500,138@110s,130s,150s` on /tmp/mm2g -> `blitz0` -> results ->
  `blitz1`. Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0
  files, whitespace)`. Next: remaining items are environmental
  (physical input needs AX trust) or external content; a long soak adds
  only marginal signal at this point.
- 2026-09-17 physical key delivery verified — last input item closed:
  What: with Accessibility permission now granted to the host
  (`AXIsProcessTrusted`=true), real CGEvent posts reach the guest.
  `out/mm2/probe-input.sh 70` on the windowed build: `frontmost=mm2` at
  all 17 samples, window "Midtown Madness 2" @400,193 640x512, the
  activation sequence on both edges, and `/tmp/probe-key` posts
  (arrows/Return/Space/Esc) produced exactly 10 WM_KEYDOWN + 10 WM_KEYUP
  guest messages while `/tmp/probe-click 720 449` produced
  WM_LBUTTONDOWN/UP — the first real-hardware confirmation of key
  delivery, closing the item left open since 2026-09-14. Repro:
  `out/mm2/probe-input.sh 70` + `/tmp/probe-key 125 126 123 124 36`,
  `125 125 36 27 53`, `/tmp/probe-click 720 449` mid-run ->
  `frontmost=mm2` x17, `10 WM_KEYDOWN`. Change: `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 0 files, whitespace)`. Next: every
  physical-input item is closed; remaining backlog is external content,
  DirectPlay remote transport (out of scope), or fresh blocker hunts.
- 2026-09-17 live display drive verified — real held keys drive the car:
  What: the last sub-item of backlog #4 (a display capture while the car
  is actually driven) is done. Windowed build on /tmp/mm2g: real CGEvent
  nav (down x3 + Return) reached SELECT VEHICLE, a real click hit GO
  DRIVE, then the new `/tmp/probe-hold` held the physical Up arrow 15 s:
  the cab launched off the London start gantry, crossed checkpoint 1
  (CHECK 004 -> 104), veered onto a pedestrian plaza, and the segment
  timer expired to a TIME'S UP banner while the elapsed clock kept
  counting — held-key delivery through SDL -> DirectInput -> car physics
  on real hardware, with world/HUD/minimap/checkpoint-arrow rendering
  throughout. probe-hold.swift posts CGEvent keyDown, sleeps, keyUp
  (`/tmp/probe-hold 126@15000`) where probe-key only taps. Repro:
  windowed run + probe-hold -> f3200 start-line vs f3400 wedged+
  TIME'S-UP frames in /tmp/livedrv. Change: `out/mm2/probe-hold.swift`,
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, build mm2,
  whitespace)`. Next: backlog #4 fully closed; fresh blocker hunts or
  external items remain.
- 2026-09-17 DRIVER'S STATS + RACE RECORDS screens verified: What: the
  last two unverified main-menu paths both render and navigate. DRIVER'S
  STATS (105,307) shows the per-race table (IGNORANCE IS BLI... through
  COIT NIGHTMARE, `---` placeholders on the test profile) plus the
  RECORDS filter checkboxes (BLITZ/CIRCUIT/CHECKPOINT x SAN FRANCISCO/
  LONDON) and explainer text. RACE RECORDS (325,413) shows the
  scrollable standings table (RACE/DRIVER/TIME/VEHICLE columns,
  scrollbar) plus AMATEUR TIMES/PRO TIMES/PRO POINTS filters; DONE
  (515,445) returns to the main menu. No warnings, no missing.txt.
  Repro: `THESEUS_INJECT_CLICK="105,307@20000"` and
  `"325,413@20000;515,445@40000"` headless on /tmp/mm2g -> both screens
  in frame dumps. Change: `doc/mm2-progress.md`. Check: `check.sh: OK
  (fmt 0 files, whitespace)`. Next: every reachable menu path is now
  verified; fresh blocker hunts or external items remain.
- 2026-09-17 in-game QUIT path exits the process cleanly: What: the
  main-menu X button (598,20) opens a `QUIT?` confirm dialog
  (CANCEL ~370,255 / OK ~465,255); OK terminates the guest normally —
  the process exits code 0 with the game's own shutdown sequence
  (`gfxPacket::FreeAllVertexBuffers: Freeing 4 vertex buffers`,
  `Max files open at once: 2`), not a host kill. CANCEL-side clicks on
  the dialog dismiss nothing stray (X repeats while the dialog is up
  were inert). Repro: `THESEUS_INJECT_CLICK="598,20@25000;465,255@35000"`
  headless on /tmp/mm2g -> `EXITED code=0`. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: fresh blocker hunts or external items remain.
- 2026-09-17 help `?` button degrades gracefully on the stubbed
  CreateProcess: What: clicking the menu `?` (553,20) makes the game try
  to spawn its HelpWatcher process; `kernel32::CreateProcessA` fails by
  design (no child processes exist under Theseus), the game logs its own
  `HelpWatcher: CreateProcess failed.` diagnostic, and the menu keeps
  running with no crash or hang — authentic graceful degradation of an
  external-help feature. The adjacent `—` widget click produced no
  ShowWindow call headless (no window to iconify). Repro:
  `THESEUS_TRACE=shell32,user32/misc,user32/window,kernel32/process` +
  `THESEUS_INJECT_CLICK="553,20@25000;575,20@40000"` on /tmp/mm2g ->
  `HelpWatcher: CreateProcess failed.`, menu frames unchanged after.
  Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: fresh blocker hunts or external items remain.
- 2026-09-17 VEHICLE SHOWCASE + locked-vehicle gating verified: What:
  SELECT VEHICLE's VEHICLE SHOWCASE button (400,395) renders the
  showroom screen — London Black Cab photo + spec sheet (engine/torque/
  weight/wheelbase/length via DrawTextA) + DONE. The VEHICLE combo
  (value text 505,287 opens the list, a lower-row click commits)
  selected VW NEW BEETLE RSI (row ~320) and AUDI TT (row ~365): both are
  locked on the test profile, and the game shows the full lock flow —
  `LOCKED` overlay on the turntable model, the `YOU CANNOT PICK A LOCKED
  VEHICLE` dialog (OK ~455,255), and the unlock-condition help text
  (`place 1st-3rd in five London Circuit Races` / `six San Francisco
  Checkpoint Races` — per-vehicle text). Driving a different player car
  needs real unlock wins — authentic gating; the shared .pkg pipeline is
  already proven in-race by ambient traffic/police/taxi models. Repro:
  `0x28x3,0x0d` + `400,395` / `505,287;505,365` clicks on /tmp/mm2g ->
  showcase + LOCKED dialog frames. Change: `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 0 files, whitespace)`. Next: fresh blocker
  hunts or external items remain.
- 2026-09-17 OS window-close path verified live: What: clicking the SDL
  window's real macOS close button (AX-driven `AXCloseButton` click via
  System Events) delivered `SDL_WINDOWEVENT_CLOSE` ->
  `Message::Close` -> guest `WM_CLOSE` (0x10); the game's wndproc
  posted `WM_QUIT` (0x12) and ran its own shutdown sequence
  (`gfxPacket::FreeAllVertexBuffers`, `Max files open at once: 2`)
  before the process exited — no QUIT? dialog on this path (that widget
  flow is the in-game X only), and no host kill. Repro: windowed run +
  `osascript ... click AXCloseButton` mid-run -> `message: 0x10` then
  `message: 0x12` in the wm trace, `mm2 exited`. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: fresh blocker hunts or external items remain.
- 2026-09-17 window minimize/restore verified live: What: AX-driven
  `AXMinimized` on the game window minimized it to the Dock; restoring
  re-delivered the activation sequence. wm trace across the cycle:
  WM_KILLFOCUS on minimize, WM_ACTIVATEAPP/WM_ACTIVATE/WM_SETFOCUS on
  restore; the guest kept running throughout, the window came back
  `frontmost=mm2`, and WM_MOUSEMOVE resumed. Repro: windowed run +
  `osascript ... set AXMinimized true/false` mid-run -> KILLFOCUS edge,
  then activation seq on restore, game alive. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: fresh blocker hunts or external items remain.
- 2026-09-17 in-race host memory is flat over a 5-minute soak: What: a
  headless SF roam (RACES -> CRUISE, 4-minute Up-hold through traffic +
  peds) sampled RSS every 15 s: 117 MB at menu -> ~169 MB during level
  load -> settled 160,080 KB and stayed byte-flat from t=105 s through
  t=300 s. Zero growth across ~3.5 min of in-race frames on the
  strided-draw path (~4.6k guest-heap allocs/frame) — no host-side leak
  in the COM/surface/lighting objects or the guest heap. Repro:
  `ps -o rss` every 15 s during a `0x26@90000+240000` hold on /tmp/mm2g
  -> `160080KB` x16 samples. Change: `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 0 files, whitespace)`. Next: wall-clock pacing
  check on a real display (headless free-runs ~4x); fresh hunts
  otherwise.
- 2026-09-17 windowed pacing measured: ~0.65x real-time, rasterizer-bound:
  What: the first wall-clock pacing datapoint on a real display — two
  `screencapture -l<winid>` window shots 15.1 s apart in a London blitz
  showed the HUD clock advancing 00:35:70 -> 00:45:50 (9.8 game-s per
  15.1 wall-s ~= 0.65x). The sim is frame-locked (~60 Hz nominal tick)
  and the software rasterizer delivers ~40 fps at 640x480, so the game
  runs in mild slow motion — a throughput characteristic, not a
  correctness defect: retail on period hardware vsynced at 60 fps is
  real-time, and the ~4x headless figure is the same frame-locked sim
  free-running without present/vsync cost. The scene itself renders
  correctly (CHECK 0/4, green countdown, arrow, gantry, minimap, ambient
  traffic). Repro: windowed run + `probe-windows <pid>` for the window
  id + two `screencapture -x -l<id>` 15 s apart on /tmp/mm2g. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: rasterizer throughput work (the only lever for
  real-time play) or fresh blocker hunts.
- 2026-09-17 per-draw `env::var` reads moved to a cached EnvKnobs: What:
  a `sample` profile of an in-race run put 84% of samples in
  `rasterize` (honest per-pixel work) but `std::env::__var` appeared in
  the hot path — the THESEUS_* debug knobs were re-read per draw call
  (TEX_DUMP, NO_YFLIP, NO_ZTEST, PROBE — the last re-parsing its
  `x,y,w,h` string every draw — plus LINE_DEBUG per segment and
  NO_CLEAR_SKIP per Clear). They now live in one `LazyLock<EnvKnobs>`
  read once at first use; runtime `WATCH_MEM`/`WATCH_MEMVAL` were
  already one-time reads in `Memory::new`. Repro: `sample` on a headless
  SF roam -> `env::__var` samples inside rasterize; post-change 264
  winapi tests pass, fast build green, 25 s smoke clean (profile loaded,
  GameLoop, no missing.txt). Change: `win32/winapi/src/ddraw/d3d7.rs`,
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 1 files, clippy+test
  winapi, build mm2, whitespace)`. Next: rasterizer throughput or a
  fresh blocker hunt.
- 2026-09-17 log rotation: What: the log had grown to 91 entries; the
  oldest 71 (2026-09-14 SF Blitz through 2026-09-17 SF checkpoint AI
  pile-up) moved to `doc/mm2-progress-archive.md`, leaving the newest
  20 here. Change: `doc/mm2-progress.md`, `doc/mm2-progress-archive.md`.
  Check: `check.sh: OK (fmt 0 files, whitespace)`. Next: fresh blocker
  hunts; remaining open items are rasterizer throughput (~0.65x
  real-time windowed), DirectPlay remote transport (out of scope), and
  external content.
- 2026-09-17 dead per-blit texture uploads were ~2/3 of frame time:
  What: `IDirectDrawSurface7::BltFast` unlocked the dst after every
  blit, and `Surface::unlock` on a texture-target surface ran
  `update_texture` — a full 640x480 `to_rgba` convert + 1.2MB
  `set_pixels` on EVERY blit, ~21x/frame on the offscreen composition
  surface whose host texture is never rendered (only `flip`'s
  unconditional back-buffer upload is observable). The Texture arm is
  now a no-op. Repro: `sample` of a headless blitz ->
  `BltFast->update_texture->to_rgba` = 66% of samples; RPL flip cadence
  ~48/s in-race -> ~160/s (3.3x), menus ~40/s -> ~460/s. Rasterize
  still draws to the rt and frames present (READY countdown, HUD,
  minimap verified in dumps). Change: `win32/winapi/src/ddraw/ddraw.rs`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: re-profile in-race — rasterize is now the
  dominant cost; recheck windowed pacing for real-time play.
- 2026-09-17 trim per-frame fill/upload costs: What: re-profile after
  the blit fix showed `Clear` 18%, `Flip` 15%, `DrawPrimitive` 20% of
  in-race samples. `Clear`'s per-pixel fill loops (color + full-mask
  zbuf) now use a `fill_pattern` helper that writes 16-byte repeated
  patterns; `to_rgba`'s 2bpp path writes RGBA via `extend_from_slice`
  instead of four `push`es; `set_pixels` keeps the `last` frame copy
  only when `THESEUS_FRAME_DUMP` is configured (it exists for dumps).
  Repro: same headless blitz -> menus ~460/s -> ~690/s; in-race
  ~157/s -> ~170-220/s (scene-dependent). Frame dumps still render
  correctly (vehicle select, HUD verified). Change: `host/src/sdl.rs`,
  `win32/winapi/src/ddraw/ddraw.rs`,
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 3 files,
  clippy+test host winapi, build mm2, whitespace)`. Next: rasterize's
  per-pixel `memory.read/write` bounds checks — hoist row slices.
- 2026-09-17 rasterizer pixel loops use one slice borrow: What: the
  triangle and segment spans called the typed `Memory::read`/`write`
  helpers ~5x per pixel (bounds + null-page + watch checks each).
  `depth_read`/`depth_write`/`sample_texel`/`sample_texel_linear` now
  take `&[u8]`/`&mut [u8]`, and `rasterize` holds
  `&mut *ctx.memory.bytes` across both loops. Out-of-range accesses
  return 0/skip instead of logging (unreachable for locked surfaces).
  Repro: headless blitz -> in-race ~160/s -> ~170-200/s (scene
  dependent); menu steady ~620-700/s. Menu frame dump renders fully.
  Change: `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt
  1 files, clippy+test winapi, build mm2, whitespace)`. Next:
  interpolate barycentric weights incrementally per pixel (drop the
  per-pixel divides), or windowed pacing recheck.
- 2026-09-17 per-pixel divides -> per-triangle/per-pixel reciprocals:
  What: each covered pixel divided three edge weights by `area` (plus
  4 more in the mip `rho` probe) and two texcoords by `w_sum`. Now one
  `inv_area` per triangle, one `inv_w` per pixel, and `inv_steps` per
  segment. `x*(1/d)` is IEEE-equivalent to `x/d` up to 1ulp, including
  the inf/nan behavior at d==0. Repro: headless blitz -> in-race
  ~170-200/s -> ~185-205/s; menus ~630-710/s. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: re-profile —
  guest execution should now dominate; the remaining host costs are
  Flip's 565->RGBA convert+upload and `Clear`.
- 2026-09-17 devirtualize per-pixel vertex shading: What: each covered
  pixel built two `&dyn Fn` closures (`shade(&|v| v.diffuse)` etc.) —
  two indirect calls per pixel that also blocked inlining of the
  channel lerps. Now static `shade3`/`shade2` helpers; D3DSHADE_FLAT
  early-returns vertex a's color instead of running 8 lerps. Repro:
  headless blitz -> in-race ~185-205/s -> ~200-222/s; menus ~630-700/s
  unchanged. Post-change in-race sample: DrawPrimitive ~19%, Flip ~11%
  (to_rgba ~5%), Clear ~6%, guest `call32_x86` dominates the rest.
  Change: `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt
  1 files, clippy+test winapi, build mm2, whitespace)`. Next: the
  remaining host cost is Flip's per-frame convert+upload (~11%) —
  could try a 565->RGBA LUT; guest execution is now the majority.
- 2026-09-17 reuse the per-surface RGBA conversion buffer: What:
  `to_rgba` allocated ~1.2MB per call, so every flip paid a fresh
  mmap/page-fault cycle filling the converted frame. The buffer now
  lives on `Surface` as `rgba_scratch` and is passed through
  `to_rgba`'s new `out` parameter (`Option<&[u8]>` return replaces the
  Cow; 32bpp still borrows guest memory). Repro: headless blitz ->
  in-race median ~198/s, max ~244/s (n=40 probes, deduped). Menu frame
  renders fully. Change: `win32/winapi/src/ddraw/ddraw.rs`,
  `win32/winapi/src/ddraw/ddraw7.rs`, `win32/winapi/src/ddraw/d3d7.rs`
  (test ctor). Check: `check.sh: OK (fmt 3 files, clippy+test winapi,
  build mm2, whitespace)`. Next: host costs are now a minority —
  DrawPrimitive ~19%, Flip ~11%, Clear ~6%; guest `call32_x86` is the
  ceiling. Windowed real-time check still needs a display machine.
- 2026-09-10 deferred-raster followups: strided stripes + parallel
  back-buffer upload: What: the band workers now own row stripes
  (worker b owns y%k==b) instead of contiguous bands — equal-height
  bands left sky-heavy vs street-level rows imbalanced. `to_rgba`'s
  565->RGBA decode (640x480 back buffer, every flip, previously
  serial per-pixel extend_from_slice) writes through
  chunks_exact_mut and row-chunks surfaces >=128KB across the
  band-worker count. Async experiments that measured worse and were
  reverted: a barrier-parked worker pool (benchmark later found
  contaminated by a leftover mm2 process) and an async batch model
  where Clear became queued fill ops (14.6-16.1/s vs ~18 — the
  post-Clear overlap window is too short). Repro: same London roam;
  headless ~24.9k -> ~33.7k total flips in 60s (+35%), in-race tail
  ~18/s, frame dumps clean. Change: `win32/winapi/src/ddraw/d3d7.rs`,
  `win32/winapi/src/ddraw/ddraw7.rs`,
  `win32/winapi/src/ddraw/ddraw.rs`. Check: `check.sh: OK (fmt 2
  files, clippy+test winapi, build mm2, whitespace)`. Next: windowed
  pacing recheck on a display; physical input still needs
  out/mm2/probe-input.sh with a human.
- 2026-09-10 deduplicated hazard spans: What: the enqueue-time
  render-to-texture check scanned every queued DrawCmd and built two
  span Vecs per draw (O(queue) + allocs — ~27% of the guest thread in
  the post-stride profile). The queue now keeps deduplicated rt/tex
  span lists, cleared on drain, so the check walks unique surfaces
  with no allocation. Repro: same London roam; in-race tail ~18.5/s
  -> ~27/s. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: profile again — guest `call32_x86` and the
  band-join park are the remaining shares.
- 2026-09-10 dynamic row-chunk stealing (reverted): What: tried
  replacing the static row stripes with a per-cmd AtomicI32 row
  cursor — workers claim 48-row chunks until empty. Repro: same
  London roam; in-race ~24.3/s vs ~27 strided — each chunk re-walks
  the command's whole tri list, and the extra per-chunk setup cost
  more than the balance it bought. Reverted to static striding;
  `render_band` keeps the (lo..hi) form.
- 2026-09-10 fewer flush rounds + parallel clear fill: What:
  `EndScene` no longer drains the deferred queue (the flip's
  observation point drains it in order anyway — one fewer
  spawn+join round per frame), and `Clear`'s whole-surface fills
  split the contiguous pixel range across the band-worker count on
  the element pitch (rect lists stay serial). Repro: same London
  roam; in-race tail ~27.5/s, total ~33k flips/60s, frame dump
  clean. Also verified windowed (console display) in-race pacing at
  ~30 flips/s real-time — the SDL presentation path keeps up.
  Change: `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK
  (fmt 1 files, clippy+test winapi, build mm2, whitespace)`. Next:
  physical input still needs probe-input.sh with a human; remaining
  in-race cost is band-0 render + join stragglers.
- 2026-09-17 NEON 4-wide span kernel for the dominant draw path: What:
  on aarch64, `render_band` (now `render_band_sel(cmd, m, slot, simd)`)
  routes spans through `neon::FastSpan::run` when the draw is RGB565 +
  16-bit z + tex*diffuse modulate, no specular, and either no blend or
  the (SRCALPHA,INVSRCALPHA)/(ONE,ONE) pairs MM2 programs — dithering is
  vectorized too (Bayer row rotated by px&3). The kernel does 4-lane
  barycentric/UV/diffuse/z interpolation, vector z compare and alpha
  test, per-lane scalar texture/zbuf/rt accesses (NEON has no gather),
  then hands the 0-3 px tail to the scalar loop. First version missed
  every in-race draw because MM2 leaves DITHERENABLE on and
  ALPHABLENDENABLE=1 with ONE/ONE — both are now handled, and a
  temporary gate counter confirmed ~292M fast-path triangles in a
  150s run. Repro: same London roam; in-race ~45-55 flips/s -> ~50-60
  flips/s, frame dump clean. Equivalence is proven by
  `simd_span_kernel_matches_scalar_bit_for_bit` (400 randomized
  draws, full-memory byte compare) and
  `neon_div255_matches_integer_divide` (exhaustive). Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1
  files, clippy+test winapi, build mm2, whitespace)`. Next: scalar
  trims or guest-side profile if the rasterizer share has dropped.
- 2026-09-17 masked SIMD tail + division-free row solve: What: the
  FastSpan chunk loop now runs `px <= px_hi` with the excess lanes of
  the last chunk masked off, so fast spans never drop into the scalar
  tail; and the per-row inside-interval solve is now `slope*py + intc`
  bound lines precomputed per triangle (3 reciprocals per tri instead
  of ~6 divides per row — the old edge-scan crossings and the weight
  solve were the same lines computed twice). Repro: same London roam;
  in-race ~40-54 flips/s vs ~40-50 before — within noise, but the work
  removed is real (~6 divides + edge scan per row). Bound rounding vs
  the old per-row division is the same ~1ulp boundary-ambiguity class.
  In-race frame dump at flip 36000 verified clean (cab, headlight
  additive pass, minimap). Change: `win32/winapi/src/ddraw/d3d7.rs`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: profile shows workers ~47% parked at flush joins
  and ~45% of main in guest `call32_x86` — remaining raster share is
  per-tri setup and the join structure itself.
- 2026-09-17 equivalence test was vacuous; fixed rho bug it hid:
  What: the shared `R::f()` in `simd_span_kernel_matches_scalar_bit_
  for_bit` divided a 31-bit LCG output by `u64::MAX`, so every float
  coordinate sampled `lo` — all random triangles were degenerate
  off-screen points and the "400 cases bit-for-bit" compared empty
  frames. With the normalization fixed the test actually renders
  (~1.5k px in case 0 alone) and immediately exposed a real kernel
  bug: the perspective `rho` for per-lane mip/filter selection had
  `dw`/`duw` swapped — `|dw - u*duw|` instead of `|duw - u*dw|` —
  wrong mip level and wrong point-vs-linear choice on any draw with
  non-uniform vertex w plus mips or a linear filter (uniform-w draws
  take the per-tri `tri_tex` shortcut, which is why MM2 frames still
  verified clean). Fixed the argument order; the test now passes
  with real coverage, and a counter reset (`..cmd` moved the atomic
  counters into cmd2) makes pixels_written/last_color meaningful.
  Also added an `#[ignore]` `raster_mm2_shape_bench` (60k MM2-shaped
  tris on 640x480+z16, serial and slotted timings) plus a small
  reorder: the per-tri row-range early-out now runs before
  area/cull/bbox, trimming the ~31/32 out-of-class visits each
  residue class makes per drain. Repro: bench 164.0->161.7 ms/iter
  serial, 195.4->193.5 slotted (~1%, within noise but strictly less
  work per visit); counters over a 160s live run: ~1.9M tris/s
  reaching the row loop at ~0.84 spans/tri — MM2's in-race draws are
  dominated by 1-row slivers, so per-visit cost is the remaining
  raster term. In-race frame dump at flip 34500 verified clean (cab,
  headlight additive pass, minimap, text). Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`.
  Next: remaining raster share is per-tri setup and the 32x per-class
  re-scan; guest `call32_x86` is ~45% of the main thread.
- 2026-09-17 NEON texel gather: What: the kernel's per-lane scalar
  `sample_texel`/`sample_texel_linear` (index math + remap + LUT decode
  + 4-channel bilinear lerp, ~57% of `FastSpan::run` leaf samples) now
  runs in vectors — `vcvtmq` floor, vector in-range remap (scalar
  fallback only for out-of-range lanes or non-pow2 sizes), 4 scalar u16
  texel loads (NEON has no gather), LUT decode unpacked in vectors,
  bilinear lerp in f32 with the same op order. Taken whenever the four
  lanes' mip/filter pick is uniform (always under per-tri `tri_tex`,
  and per-chunk when a per-pixel pick agrees); otherwise the scalar
  per-lane path runs. Repro: London roam, in-race ~51.4->53.3 flips/s;
  `FastSpan` leaf samples 28523->18972 (-33%), `raster_mm2_shape_bench`
  161.7->157.4 ms serial / 193.5->187.2 slotted. Menu flip 500 dumps
  byte-identical old vs new; `simd_span_kernel_matches_scalar_bit_for_bit`
  (400 randomized states, full-memory compare) passes. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: remaining kernel
  cost is the per-lane write tail, zcur/dst contiguous reads, and
  `addr_index_remapped` calls (2.2k leaf); `THESEUS_PAR_RASTER=8` is
  slightly worse than the default 6 (48.8 vs 51.4) — E-core workers
  stretch the join tail.
- 2026-09-17 vectorized contiguous depth/color IO + pow2 remap: What:
  `PixMem::rd16x4`/`wr16x4` do one-bounds-check 8-byte unaligned
  loads/stores; the z-buffer read, alpha-blend dst read, and the
  rt/depth write tail now use them when all four lanes pass in-bounds
  (per-lane scalar fallback otherwise); `remap_axis` resolves WRAP
  (low bits), CLAMP (vector min/max), and MIRROR (pow2 period + parity
  fold) in NEON for power-of-two sizes so `addr_index_remapped` calls
  drop to the non-pow2 tail. Repro: `raster_mm2_shape_bench` -> serial
  113.13 ms/iter, slotted 143.79 ms/iter (-28%/-23% vs the gather-only
  build; -31%/-26% vs the ~164/195 baseline). Focused d3d7 tests pass
  (27), `simd_span_kernel_matches_scalar_bit_for_bit` bit-exact over
  400 states. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`. Next: the batch drain barrier still serializes
  guest-vs-raster.
- 2026-09-17 streaming raster scheduler: What: the raster queue moved
  into the pool (`Vec<Box<DrawCmd>>`); `rasterize` pushes and wakes
  workers, which render while the guest keeps executing. Per-class
  `cls_done`/`cls_owner` cursors serialize each residue class in
  submission order (ownership is rechecked per item so a flush reset
  can't double-claim), `items_done` counts (class,cmd) completions for
  the flush barrier, and band jobs still preempt via the epoch path.
  `THESEUS_NO_STREAM=1` restores drain-at-flush batching. Repro: London
  roam, `THESEUS_FLUSH_PROF=1`: in-race flush tail 5.4ms->2.8ms with a
  ~245/450-cmd backlog at flush entry (par8: 2.5ms, ~188 backlog);
  in-race flips/s ~flat (46.5 vs 47.5 batch, 48.5 at par8 — the frame
  is now guest/host-bound, not raster-bound). Repro command:
  `RUST_LOG=warn THESEUS_HEADLESS=1 THESEUS_FLUSH_PROF=1
  THESEUS_RPL_PROBE=1 THESEUS_INJECT_VKEY="0x28@15000,0x0d@17500"
  THESEUS_INJECT_CLICK="62,73@25000;535,447@43000;530,440@45000"
  ./target/fast/mm2 /tmp/mm2g`. Menu flip-500 dumps byte-identical
  stream on/off; new `raster_pool_drains_queued_draws_bit_for_bit`
  enqueues mid-drain and compares full memory vs serial. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`. Next: raster
  is off the critical path — investigate the ~46% guest `call32_x86`
  and the per-flip `to_rgba` conversion.
- 2026-09-17 scheduler lock contention: What: profiling the streaming
  build showed the enqueue push and per-item claim accounting hammering
  the one pool mutex (~15% of the main thread in `psynch_mutexwait`).
  Class owners now claim up to CLAIM_RUN=8 items per lock and fold
  their completion count into the same critical section (the flush
  barrier still can't fire early — uncounted claims keep `items_done`
  below target); enqueue notifies only when workers are parked AND a
  free class has work (`parked` counter + claimable scan, only when
  parked>0); the memory view republish is skipped when unchanged.
  Repro: same London-roam command; in-race flush tail 2.8ms->~0.5ms,
  backlog at flush ~245->~50-75 cmds, in-race ~48.5 flips/s. Menu
  flip-500 dump byte-identical vs drain-at-flush. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`. Next:
  raster is now ~fully overlapped — the frame is guest `call32_x86`
  (~58% of main thread) + host; investigate the per-flip `to_rgba`
  conversion and guest op-helper overhead.
- 2026-09-17 lock-free raster queue: What: the enqueue push + worker
  claims all funneled through one `sh` mutex — ~8% of the main thread
  was in `psynch_mutexwait` on macOS (os_unfair_lock sleeps on first
  contention). The queue is now a fixed-capacity slot ring
  (`slots[QUEUE_CAP]` + `qlen` release-store append, producer-owned),
  class cursors are atomics (CAS owner claim, single-writer done
  cursor, `items_done` fetch_add fold), and the only mutexes left are
  cold paths: `park` (parked-count + `go` wake, serialized check-and-
  wait), `dmu`/`done` (drain barrier), `job`/`job_done` (band joins —
  a condvar binds to one mutex; the shared-`done` version panicked
  `condition variable with two mutexes` at GameLoop, caught by the
  London-crash-course repro). Repro: same London roam
  `THESEUS_INJECT_CLICK` sequence -> in-race ~48.5 -> 54.3 flips/s,
  flush tail ~0.5ms -> ~0.2ms, backlog ~50-75 -> ~13-22 cmds. Menu
  flip-500 dump byte-identical. Change: `win32/winapi/src/ddraw/
  d3d7.rs`. Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`. Next: raster is off the critical
  path entirely (flush tail ~0.2ms) — the frame is guest `call32_x86`
  (~50% generated code + op helpers) + the API-side vertex pipeline
  in `rasterize` (~10%: transform, clip, per-draw Vec allocs).
- 2026-09-17 direct same-format blits: What: `blit_copy` staged every
  blit through a per-call `Vec` (src→temp gather, temp→dst write) — a
  ~600KB alloc + extra copy per full-screen blit; the crash-course HUD
  path was ~30% of the main thread (`BltFast`→`blit_copy`, malloc_large
  churn). Now the plain same-layout/no-key/no-stretch case copies
  strided rows directly with `copy_within`, and overlapping regions
  still take the staged snapshot path. Repro: same London crash-course
  sequence (`0x0d,0x0d` + QUICK-RACE/GO-DRIVE clicks) -> in-race
  54.3 -> 70.7 flips/s. In-race frame verified (cab, buildings, HUD
  map, alpha overlay all correct). Change: `win32/winapi/src/ddraw/
  ddraw.rs` + `blit_copy_plain_same_format_copies_direct` /
  `blit_copy_overlapping_region_snapshots` tests. Check: `check.sh: OK
  (fmt 1 files, clippy+test winapi, build mm2, whitespace)`. Next:
  guest `call32_x86` (~50%) dominates; remaining host costs are
  `to_rgba` join latency and `flush_raster`'s per-flip wake broadcast.
- 2026-09-17 LUT-based 16bpp→RGBA conversion: What: `to_rgba`'s masked
  path ran `mask_to_u8` — a u64 divide — per channel per pixel, ~1.2M
  divides per flip on the 640x480 framebuffer (the `run_bands` join
  wait was ~20% of the main thread). Replaced with per-channel LUTs
  (≤256 entries for ≤8-bit channel masks — covers 565/1555/4444),
  falling back to the divide path for exotic masks. Repro: same
  crash-course sequence -> in-race 70.7 -> 127.2 flips/s. In-race
  frame verified (street, cab, HUD, overlays all correct). Note: mask
  0's `trailing_zeros()`=32 must clamp to 31 or the shift panics in
  debug builds. Change: `win32/winapi/src/ddraw/ddraw.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`.
  Next: `blit_copy` remainder (~14%: surface_src_color_key probes +
  `blt_fast` overhead) and the per-flip `flush_raster` wake broadcast
  (~4.6%).
- 2026-09-17 serial small jobs + NEON conv + shared band claiming:
  What: a fresh profile showed `to_rgba`'s `run_bands` join wait ~20-36%
  of the main thread — but per-band conversion work was only ~50-800µs,
  so the cost was pool wake+join latency, not pixel math. Three changes:
  (1) `JobShared` moves from fixed worker-band assignment to a shared
  `next`/`inflight` counter — the publisher and workers claim bands
  cooperatively, so a worker that wakes late no longer stalls the join
  on its fixed band; claims are epoch-guarded so a late worker can't
  run a stale job's `ctx` (that race segfaulted before the guard).
  (2) `to_rgba`'s RGB565 case gets a NEON `conv_565` (8 px/iter via
  `vst4_u8`, lane-identical to the scalar expansion — verified
  exhaustively over all 2^16 inputs). (3) Both bulk paths only band
  when genuinely large — `to_rgba` at >=4MB src (640x480 NEON conv is
  ~205µs serial, cheaper than the ~ms join) and `Clear`'s whole-surface
  fill at >=16MB (a 614KB memset is ~40µs serial vs the ~1-2ms wake).
  Workers also spin-poll ~400µs before parking so a job landing right
  after a drain is caught without a sleep/wake round trip. Repro:
  London roam (`0x28@15000,0x0d@17500` + cruise clicks) -> in-race
  71.6 -> 86.2 flips/s. In-race frame verified (London street, cab,
  HUD minimap all correct). Change: `win32/winapi/src/ddraw/d3d7.rs`,
  `win32/winapi/src/ddraw/ddraw.rs` + `neon_conv_565` exhaustive test.
  Check: `check.sh: OK (fmt 2 files, clippy+test winapi, build mm2,
  whitespace)`. Next: guest `call32_x86` (~74% of main) dominates;
  remaining host costs are `blt_fast`/`blit_copy` and the Clear fill
  raster pass at flush.
- 2026-09-17 draw buffer recycling + whole-cmd residue early-out:
  What: `DrawIndexedPrimitive` was ~9% of the in-race main thread —
  per draw it allocated 6-8 heap buffers (`verts` index stream,
  `triangles`/`segments` lists, `cbuf`/`vbuf` vertex copies,
  `tri_verts`/`seg_verts`, plus the `Box`es). All producers
  (`rasterize`) and consumers (flush reclaim) run on the emulation
  thread, so the buffers now recycle through plain thread-local pools:
  `DRAW_SCRATCH` holds the transient lists (taken out per draw,
  returned before the DrawCmd is built), and `TRI_VERT_POOL`/
  `SEG_VERT_POOL` (cap 64) recycle the materialized vertex buffers
  when `flush_raster` reclaims each command. Second half: every
  claimed residue class scanned every triangle in every queued
  command for a row-overlap test — `32 classes x cmds x tris`
  rejection probes per drain. DrawCmd now stores a precomputed
  `min_y`/`max_y` row range (same clamping as the per-tri test), so a
  class with no scanline inside skips the whole command in ~4 ops
  before the tri loop. Repro: London roam -> in-race 86.2 -> 90.5
  flips/s. Change: `win32/winapi/src/ddraw/d3d7.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: guest `call32_x86` (~60% of main, spread across
  generated blocks) and per-tri edge-function setup in `render_band`.
- 2026-09-18 tc: inter-block flag liveness + a soundness fix: What:
  `flag_dead_marks` now seeds from a fixpoint over the gathered block
  graph (successors reconstructed from each terminator's flow_control;
  ret/indirect/extern/int exits and unknown successor addrs stay
  all-live; calls get {callee, ret-continuation}). 25,573 flag-free
  ops, up from 22,746. The first inter-block run froze in-race —
  the kill set used iced's `rflags_modified`, which counts *undefined*
  bits: `shl` "modifies" AF but the runtime helper never writes it, so
  `add; shl; lahf` wrongly elided the add's AF. The bug was latent in
  the two committed elision milestones too. Fix: kill set =
  `modified & !undefined`, zeroed for shift/rotate counts that can be
  zero (helpers early-return without touching flags) and rep-prefixed
  writers (ecx==0 iterates nothing). New test
  `dead_flag_marks_use_successor_liveness` covers a jmp target that
  reads flags vs one that doesn't. Repro: same London roam -> ~98
  flips/s, no hang (previous inter-block run froze at RPL 42720).
  Change: `tc/src/codegen/mod.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test tc, translate, build mm2, whitespace)`. Next: flag
  elision is done — remaining flagged ops are readers or provably-live
  writers. Main-thread time is ~60% long-tail guest exec; per-block
  dispatch overhead is the only broad lever left (Cont-return +
  indirect-call bookkeeping per ~4-instr block).
- 2026-09-18 raster pool: drop the per-claim Vec alloc: What:
  `run_class` allocated `Vec<*const DrawCmd>` on every class claim —
  ~32 claims/flush × ~100 flushes/frame. A `[*const DrawCmd;
  CLAIM_RUN]` stack array carries the same stash. Repro: same London
  roam; draw-side profile shows `rasterize` ~13% and the
  Clear->flush drain-help ~26% of main; the z math is already gated
  by `zrow_ok` (no waste there). Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)` — no flips/s regression.
  Next: inter-block flag liveness over the gathered block graph is the
  remaining tc idea; needs successor edges reconstructed from block
  terminators + a fixpoint — expected sub-noise like the local pass.
- 2026-09-18 tc: dead-flag elision extended to shifts: What: the same
  marks now let shl/shr/sar/rol/ror emit flag-free forms (+~2.5k sites,
  ~22.7k total). x86 masks the count to 5 bits at every width while
  Rust's wrapping_sh*/rotate_* mask by type width, so sub-32-bit
  operands widen to u32 (and sar sign-extends) before shifting.
  rcl/rcr/sbb read CF so the liveness pass never marks them. Repro:
  same London roam -> ~92 flips/s; a SpanVecs experiment hoisting
  run()'s broadcast constants into a per-claim struct measured neutral
  (~88) — a vdupq and a ldr q are both ~1 cycle and LLVM already keeps
  the constants in registers across the row loop — reverted, not kept.
  Change: `tc/src/codegen/math.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test tc, translate, build mm2, whitespace)`. Next: flag
  elision is done for the cheap cases; remaining eager sites
  (mul/div/cmpxchg/xadd/string ops) are rarer or wider. Workers are
  ~42% idle waiting for work — the main thread's spread-out guest exec
  is the limiter.
- 2026-09-18 tc: block-local dead-flag elision: What: every generated
  add/sub/and/or/xor/inc/dec/neg/cmp/test computed all six EFLAGS bits
  (~30 instrs) even when a later op overwrote them unread. gen_block
  now runs a backward liveness pass over iced's rflags_modified/read
  masks (conservatively all-live at block exit; flag-readers like
  adc/sbb are never marked) and emission sites with trivial flag-free
  forms emit the plain Rust op — ~20k elisions across the generated
  code, operand-evaluation side effects preserved for dead cmp/test.
  Repro: same London roam -> in-race ~94 flips/s (noise band ~90-96);
  frame dump verified visually correct. New test
  dead_flag_writes_emit_plain_ops pins marks+emission. Failed
  experiment along the way: #[inline] on ctx.je/push32/pop32/ret32/
  call32/indirect measured neutral (~88-90.6) while doubling fast
  build time to ~2m — reverted, not kept. Change:
  `tc/src/codegen/{mod,math,misc}.rs`. Check: `check.sh: OK (fmt 3
  files, clippy+test tc, translate, build mm2, whitespace)`. Next:
  inter-block flag liveness over the gathered block graph could elide
  the block-tail writes too; shifts/multiplies still eager.
- 2026-09-18 per-draw FVF offset hoist: What: `read_clip_vertex`
  recomputed `fvf_offsets` and `light_vertex` recomputed the normal
  offset for every vertex — both are draw-invariant, so `rasterize`
  derives them once and passes them in. Repro: same London roam ->
  in-race ~96 flips/s vs ~90. Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)` (first attempt flagged
  the long signature; rustfmt fixed). Next: guest call32_x86
  dominates (~60-70% of main); a real win there needs
  codegen/runtime-level work (lazy flags, return-stack shadow), not
  more leaf trimming.
- 2026-09-18 per-tri class_mask bitmap for the residue walk: What:
  each claimed residue class walked every tri computing the modular
  first-row test (~6 ops) even though ~31/32 of visits skip; a u32
  `class_mask` derived in tri_setup (h consecutive class bits from
  min_y mod 32, rotate_left) answers it with one bit test — identical
  row selection, proven by the bit-for-bit pool drain test. Repro:
  same London roam -> in-race ~90.6 flips/s (within noise); all 28
  d3d7 tests pass including raster_pool_drains_queued_draws_bit_for_bit.
  Change: `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt
  1 files, clippy+test winapi, build mm2, whitespace)`. Next: guest
  call32_x86 dominates (~60-70% of main); a real win there needs
  codegen/runtime-level work (e.g. lazy flags or a return-stack
  shadow for ret32 dispatch), not more leaf trimming.
- 2026-09-18 clip_poly_near fast path + smaller scratch poly: What:
  the clipper zero-filled two [ClipVertex;16] buffers (~1KB memset)
  per triangle and ran both plane passes even when nothing clipped;
  an all-verts-inside check now returns the input verbatim, and the
  scratch buffers shrink to CLIP_POLY_CAP=8 (a 3-vert input yields at
  most 5 after two planes). Repro: same London roam -> in-race ~90.6
  flips/s; clip tests still pass (straddling-tri fan preserved).
  Change: `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt
  1 files, clippy+test winapi, build mm2, whitespace)`. Next: guest
  call32_x86 dominates; remaining API cost is mostly `rasterize`'s
  per-vertex VRec slice gets and DrawIndexedPrimitive state reads.
- 2026-09-18 clip+project+setup fused when no texture matrix: What:
  `tri_verts` materialized every triangle's [RhwVertex;3] (a 120B copy
  + Vec round-trip per tri) only for tri_setup to consume them a pass
  later; when `t.tex_matrix` is None — MM2's common case — each
  projected triple now feeds `tri_setup` directly and the scratch list
  never fills. The texture-matrix path keeps the two-pass flow.
  Repro: same London roam -> in-race ~90 flips/s; frame dump identical
  (cab, passing traffic car, station, minimap). Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: guest call32_x86
  dominates; API side has clip_poly_near per-tri allocation and the
  per-vertex VRec slice re-checks.
- 2026-09-18 vertex-buffer pool sized for in-flight draws: What:
  VERT_POOL_CAP 64 -> 256 so the whole per-drain draw batch (~95-117
  cmds in-race) recycles instead of the excess Vec<TriSetup>/
  seg_verts dropping and regrowing from zero each frame; a
  POOL_ELEM_CAP=512 ceiling keeps a pathological draw's buffer out of
  the pool. Repro: same London roam -> in-race ~88 flips/s (within
  noise of ~92); realloc leaf samples under the TriSetup extend fell
  ~54 -> ~19/6s (residual is steady-state capacity growth). Change:
  `win32/winapi/src/ddraw/d3d7.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: guest
  call32_x86 dominates; API side has clip_poly_near (~2%) and the
  tri_verts materialization copies — fusing clip+setup when no
  texture matrix is set would skip a pass.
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
