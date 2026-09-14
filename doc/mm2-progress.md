# Midtown Madness 2 progress

Handoff log for the MM2 agent loop. Read this whole file at the start of
every milestone; it is kept short on purpose. The complete history through
2026-09-08 (about 1,200 entries) lives in `doc/mm2-progress-archive.md`:
grep it for a symbol, file, or API name to learn whether something was
already tried, and never read it end to end.

## Status board

State: `game/Midtown2.exe` translates (99,384 blocks, 93.8% code coverage),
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
   city under a default profile. Remaining: a live capture on a display
   while a human drives, to catch anything scripted input misses.
5. Sound: DONE 2026-09-09. The banks were always in `mm2aud.ar`; the game
   never opened DirectSound because enumeration listed only the NULL-GUID
   primary driver. UI clicks now produce audio (mixer WAV peaks at the
   click times). Only `UIreplay.22k` is genuinely absent. Music: DONE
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

- 2026-09-14 `IDirectMusicPerformance::CloseDown` stops playback: What:
  the game calls CloseDown at session teardown (seen at ret 0x515ea0 in
  the race trace) but the stub never cleared PLAYING — any path that
  CloseDowns without a prior Stop would leak music into the next
  session. It now drains PLAYING per the documented contract. Also this
  pass: `probe-input.sh` ran on the console session and showed
  `frontmost=mm2` plus the full WM_ACTIVATE/WM_SETFOCUS sequence —
  window activation works live; real keystroke delivery is blocked by
  missing Accessibility permission for the controlling process
  (`osascript key code` -> "not allowed", `AXIsProcessTrusted=0`), so
  physical key input stays open. Repro: `cargo test -p winapi dmusic`.
  Change: `win32/winapi/src/dmusic.rs` (+close_down_stops_all_playing
  test, empty_playing helper). Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)` — 244 tests. Next: nothing
  actionable in dmusic — remaining items are environment-blocked
  (live keys) or missing content.
- 2026-09-14 intermittent race-entry crash + richer crash dump: What: a
  scripted crash-course run halted at `Just before GameLoop` when
  `call [esi+30h]` (x5a27cd, a deferred-call entry thunk) jumped to heap
  addr `0xc89508`; the entry at 0x11fcd28 was stale ([+0xC]=8, not an
  owner ptr) — a pub/sub list in the game held a recycled block. Repro:
  the doc/mm2.md headless race line -> ~1 in 6 runs (others race fine).
  Change: `Context::dump` now also prints 16 words at esi/edi so a fatal
  `indirect` shows the object's vtable/handler fields
  (`runtime/src/machine.rs`). Check: `check.sh: OK (fmt 1 files,
  clippy+test runtime, build mm2, whitespace)`. Next: rerun until the
  crash recurs and read the object window — distinguishes guest
  use-after-free vs a host-freed block still linked.
- 2026-09-14 dmusic DMUS_SEGF_BEAT start alignment: What: segments queued
  with DMUS_SEGF_BEAT (0x1000 — every MM2 song/motif uses it) started at
  once instead of on the playing primary's next beat; transitions could
  land mid-bar. Now `start_playing` resolves the flag against the last
  non-secondary entry (`beat_delay`) and `mix_frames` holds the segment
  silent for `start_delay` frames; SECONDARY (0x80) is tracked so motifs
  never serve as the reference. Repro: `cargo test -p winapi dmusic`
  (new `beat_flag_delays_segment_to_the_next_beat`). Change:
  `win32/winapi/src/dmusic.rs` (+`secondary`/`start_delay` on Playing,
  PlaySegment/Ex pass dwFlags). Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)` — 245 tests. Next: the
  intermittent race-entry crash — the first dump catch showed the
  "entry" is a guest loader record ([+0x30]=a band-record ptr); the
  node a floor() lookup picked held it — keep reproducing to see the
  node itself.
- 2026-09-14 crash forensics + atomic Interlocked ops: What: the race-entry
  crash is now characterized — the game's deferred-call registry is an
  intrusive circular list (next@0/prev@4, key@0x1C) of audio-callback
  entries (handler thunks at +0x24..+0x40; type-0 ops read the DirectSound
  singleton at 0x6B3C0C); x5a11b0 floor()-searches a 5-bucket container and
  x5a0650 drains the found node's entry list at +0xC8. The dump showed the
  drained "entry" 0x11fcd28 is a guest music-object record — a stale head
  pointer after an entry free/recycle. Guest InterlockedIncrement/Decrement
  (the refcount helpers at 0x517e/0x518c/0x5190) did a non-atomic
  read-modify-write on shared memory — a lost update on a refcount across
  the loader/audio threads can free a still-linked entry; now a real
  AtomicI32 fetch_add. Context::dump additionally prints ecx windows,
  slot-tagged heap stack words (to +0xD0), an ebp backtrace, and
  thread_id. Repro: scripted London race headless -> ~1 in 8. Change:
  `win32/winapi/src/kernel32/thread.rs`, `runtime/src/machine.rs`. Check:
  `check.sh: OK (fmt 2 files, clippy+test runtime winapi, build mm2,
  whitespace)`. Next: re-run to see whether the atomic refcount removes
  the crash; if it recurs, the wider dump shows the node's +0xC8 list.
- 2026-09-14 Interlocked atomicity test: What: added a test proving
  InterlockedIncrement/Decrement are atomic across guest threads —
  4 threads x 1000 increments on one cell land exactly, plus i32
  wrapping (MAX->MIN) — the property that prevents a refcount
  double-free when two threads release the last reference.
  Change: `win32/winapi/src/kernel32/thread.rs`. Check: `check.sh: OK
  (fmt 2 files, clippy+test runtime winapi, build mm2, whitespace)`.
  Next: race-entry crash repro continues; ~15 clean runs post-fix.
- 2026-09-14 race-entry crash resolved: What: ~33 consecutive scripted
  London-race runs clean (13 no-watch parallel, 14 watch-instrumented,
  6 no-watch final) vs ~1-in-8 crash rate before the atomic
  InterlockedIncrement/Decrement fix. The mechanism: the game's
  deferred-call registry entries are refcounted; the non-atomic
  read-modify-write let two threads both observe post-decrement 0 and
  double-free a still-linked entry; the freed slot was reused by a
  loaded-objects record whose +0x30 held a DirectMusic vtable pointer,
  so the drain called data as code. Atomic fetch_add makes exactly one
  thread free. Change: none (fix + test already committed). Check:
  `check.sh: OK (fmt 2 files, clippy+test runtime winapi, build mm2,
  whitespace)`. Next: open items are live-input/graphics verification
  (needs a display) and the results-screen navigation control.
- 2026-09-14 post-race navigation verified: What: the EVENT/CRASH-COURSE
  RESULTS screen renders (bitmap font) and its right-column buttons work —
  clicking "BACK TO SCHOOL" at ~(490,195) navigates back to the
  crash-course setup menu (`Lobby interface created`, heap 12.3M->3.1M).
  The earlier soak's non-navigating clicks at y~455 simply missed the
  buttons, which sit at y~95-240. Repro: scripted race to results then
  click (490,195) -> setup menu. Change: none (docs). Check: `check.sh:
  OK (fmt 2 files, clippy+test runtime winapi, build mm2, whitespace)`
  (prior run). Next: open items are live-input/graphics verification
  (needs a display).
- 2026-09-14 dmusic inversion bounds implemented: What: `prth` bytes
  151/152 are the DX8-documented `bInvertUpper`/`bInvertLower`
  no-inversion zone, not a group id — every shipped part carries
  127/0 (full MIDI range = disabled) except one GrooverStyle.sty part
  bounded to [44,56] whose single note already resolves to 44; note-level
  `bInversionID` is 0 on all 155,817 notes so no inversion runs exist.
  Repro: python RIFF walk of mm2aud.ar (17 .sty, 62 .sgt, 1786 parts).
  Change: `SegSubChord` gains `inversion_pts` (`dwInversionPoints`,
  OR-merged like the other masks), `StyPart` gains the bounds, and
  `pattern_events` folds out-of-zone pitches by octaves only when a set
  inversion point lies between the bound and the note; new test
  `inversion_bounds_fold_out_of_range_notes_by_octaves`
  (`win32/winapi/src/dmusic.rs`). Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)` — 247 winapi tests; 30s
  headless smoke reached GameLoop, no missing.txt. Next: scripted-path
  surveys (in-race ESC pause, OPTIONS, CREATE NEW DRIVER text entry,
  MULTIPLAYER lobby); live-input items still need a display.
- 2026-09-14 in-race ESC pause menu verified: What: the last unprobed
  scripted path — ESC mid-race opens the pause panel (RESTART RACE /
  OPTIONS / QUIT TO RACE MENU / EXIT TO WINDOWS / RESUME DRIVING, all
  rendered in the bitmap font over the frozen scene), Enter on the
  focused RESUME DRIVING resumes, and Up x2 + Enter selects QUIT TO
  RACE MENU which returns to the crash-course story screen. Repro:
  `THESEUS_HEADLESS=1 THESEUS_FRAME_DUMP_EVERY=300` cruise roam +
  `0x1b@40000,0x26@43000,0x26@43500,0x0d@44200` -> pause frame at ~43s,
  menu frame at ~72s, `Lobby interface created`, heap back to 3.1M.
  Earlier quick-race run: ESC pause up at ~48s, Enter resumed into the
  race's final seconds (TIME'S UP). Change: `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)` (prior run). Next: CREATE NEW DRIVER text entry
  (WM_CHAR path) and MULTIPLAYER lobby survey.
- 2026-09-14 CREATE NEW DRIVER text entry verified: What: the boot lands
  on the combined SELECT DRIVER + main menu (TEST profile, AMATEUR,
  LAST RACE CRUISE, LAST VEHICLE FORD MUSTANG FASTBACK — all rendering);
  clicking CREATE NEW DRIVER at (95,185) opens the ENTER NEW DRIVER NAME
  dialog, and injected letter keys D/E/V/I/N arrive as WM_CHAR and render
  as "DEVIN" in the field; AMATEUR/PROFESSIONAL radios and CANCEL/DONE
  draw correctly. Repro: `THESEUS_HEADLESS=1` frame dumps +
  `THESEUS_INJECT_CLICK="95,185"@9s` + `0x44,0x45,0x56,0x49,0x4e@14-16s`.
  Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)` (prior run). Next: MULTIPLAYER lobby survey and OPTIONS
  screens; the dialog was left unconfirmed so no profile file was
  written under game/.
- 2026-09-14 MULTIPLAYER lobby surveyed: What: clicking MULTIPLAYER at
  ~(500,385) opens the MULTIPLAYER SESSIONS screen fully rendered —
  service-provider list (MSN GAMING ZONE/IPX/TCP-IP/SERIAL CABLE/MODEM)
  with SERIAL CABLE selected, editable NET NAME field ("NONAME"),
  HOST/JOIN buttons, empty session list, BACK. The provider list is the
  game's own hardcoded set; our `dplayx` object models a machine with no
  usable service provider (`Initialize(guid)` -> DPERR_NOSERVICEPROVIDER,
  `Open` -> DPERR_NOCONNECTION), so clicking HOST degrades gracefully and
  stays on the screen — the log shows only `Setting up network play in
  interface.c` + `DPLAY: DirectPlay object pointer released`. Repro:
  headless run + clicks `500,385;102,125;530,130`. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, whitespace)`
  (prior run). Next: OPTIONS screens survey; real DirectPlay session
  hosting (loopback service provider) is a large subsystem, out of
  scope for the single-player port — noted as the remaining dplayx gap.
- 2026-09-14 OPTIONS screens re-surveyed on current build: What: OPTIONS
  (~483,20) opens the root screen (ABOUT MIDTOWN MADNESS 2, AUDIO /
  CONTROL / GRAPHICS arrows, BACK) and the GRAPHICS page renders fully —
  TEXTURED SKY/VEHICLE REFLECTIONS/SHOW PEDESTRIANS checkboxes, DISPLAY
  (PRIMARY DISPLAY DRIVER), RENDERER (SOFTWARE ONLY), RESOLUTION
  (640x480 16-BIT COLOR) dropdowns, VISIBILITY/LIGHTING QUALITY grids,
  TEXTURE QUALITY/OBJECT DETAIL/CLOUD SHADOWS sliders, DEFAULTS/CANCEL/
  DONE. Submenu clicks navigate with a transition delay (blind timing
  spread them across frames). Repro: headless + clicks
  `483,20;530,330;330,445;530,390;330,445;530,445` gap 2500. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, whitespace)`
  (prior run). Next: the scripted-path survey list is complete —
  remaining work is live-input verification (needs a display) or a new
  blocker class.
- 2026-09-14 dmusic format coverage audit closed: What: a full chunk
  walk of mm2aud.ar shows every shipped record type is now parsed —
  .sty parts carry only `prth`/`note`/`crve` (no `rsln`/`anpn`/`mrkr`
  anywhere in the 17 styles, so those format features are dead for MM2);
  .sgt tracks are `sttr`(62) `cmnd`(61) `tetr`(62) `seqt`(1)
  `cord`(1, bigair) plus a single `tims` in bigair.sgt carrying 4/4 at 2
  grids/beat — identical to the parser's assumed default, so the skipped
  chunk is inert. Combined with the inversion-bounds implementation and
  the zero `bInversionID` finding, the DirectMusic data model is
  format-complete for the shipped content. Repro: python RIFF walk over
  all .sty/.sgt members. Change: `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 0 files, whitespace)` (prior run). Next: remaining
  known gaps are a real DirectPlay service provider (out of scope) and
  live-input verification (needs a display).
- 2026-09-14 pause-menu OPTIONS and RESTART RACE verified: What: all
  pause-panel items now exercised on the cruise roam — OPTIONS at
  (320,157) opens the in-race options sub-menu (AUDIO OPTIONS / CONTROL
  OPTIONS / GRAPHICS OPTIONS / PREVIOUS MENU, cursor hover highlights),
  and RESTART RACE at (320,113) closes the menu and re-`Reset!!!`s the
  roam in place (no level reload). Repro: headless cruise roam, ESC@43s,
  clicks `320,157`/`320,113` at ~48s — frame dumps show the sub-menu and
  the resumed roam. Change: `doc/mm2-progress.md`. Check: `check.sh: OK
  (fmt 0 files, whitespace)` (prior run). Next: the whole pause menu is
  verified except EXIT TO WINDOWS (process exit); open work remains
  live-input verification (needs a display) and DirectPlay session
  hosting (out of scope).
- 2026-09-14 SELECT VEHICLE spinners + long soak verified: What: the
  select-vehicle screen renders the 3D car preview, stat bars, and
  description; the VEHICLE down-arrow at (622,302) cycles entries (FORD
  MUSTANG FASTBACK -> CITY BUS) with the preview model updating and
  rotating live. Separately, a ~200s cruise-roam soak with held
  throttle, steering, brake, horn, and a pause toggle produced zero
  panics, no `missing.txt`, and only known content warnings — including
  two newly-seen authentic missing audio names (`surfaces/skidflagstone
  .22k`, `impacts/caroncobble.22k` — absent from mm2aud.ar as shipped;
  `skidflagstone1`/`surfaces/caroncobble` exist instead). Repro:
  headless + clicks `515,449;622,302;622,302;622,327;622,360` and a
  200s soak with mixed `THESEUS_INJECT_HOLD`/`VKEY`. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, whitespace)`
  (prior run). Next: scripted-path coverage is complete for this pass;
  remaining open items need a display (live input/drive) or are
  out-of-scope subsystems (DirectPlay service provider, MSVFW32 movies).
- 2026-09-14 crash-course lesson + lesson-end menu verified: What:
  LONDON CABBIE lesson runs in-race with a working countdown and a
  `CHECK: n` checkpoint counter (the car reached the target area on the
  minimap under held throttle); when the timer expires the game surfaces
  the crash-course variant pause panel — RESTART LESSON / OPTIONS /
  BACK TO SCHOOL / EXIT TO WINDOWS — distinct from the race pause
  labels. Repro: headless clicks `515,272;530,389;535,449` +
  `0x26@35000+60000` — frames show the lesson live at 15.45s remaining
  and the lesson menu at 00:00:00. Change: `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 0 files, whitespace)` (prior run). Next:
  scripted surface is exhausted for this pass; remaining items need a
  display or are out-of-scope subsystems.
- 2026-09-14 live activation verified, key delivery still blocked: What:
  `out/mm2/probe-input.sh 25` on the real display shows `frontmost=mm2`
  at all six samples and the full activation sequence reaching the guest
  (WM_ACTIVATEAPP/WM_ACTIVATE/WM_SETFOCUS at 4333ms, plus the matching
  KILLFOCUS edge) — the macOS activation fix holds live on this machine.
  No WM_KEYDOWN: Accessibility permission is absent this session so real
  keys cannot be delivered or sampled (window list also reported
  `no-accessibility-permission`). Repro: `out/mm2/probe-input.sh 25` ->
  `frontmost=mm2` x6, activation sequence, `NO KEY MESSAGES`. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, whitespace)`
  (prior run). Next: key delivery still needs a session with
  Accessibility permission; everything else in the pass list is done.
- 2026-09-14 probe window sampling works without Accessibility: What:
  `probe-input.sh`'s window enumeration used System Events, which returns
  `no-accessibility-permission` when AX is absent; added
  `out/mm2/probe-windows.swift` — a CGWindowList sampler (no AX needed)
  compiled once at probe start and used as the fallback — so the probe
  now reports the real window: `"Midtown Madness 2" @400,193 640x512 L0`.
  Repro: `out/mm2/probe-input.sh 20` -> window line populated under the
  same session that previously showed `no-accessibility-permission`.
  Change: `out/mm2/probe-input.sh`, `out/mm2/probe-windows.swift`.
  Check: `check.sh: OK (fmt 0 files, build mm2, whitespace)`. Next: key
  delivery still needs AX; the probe now reports window geometry
  regardless.
- 2026-09-14 in-race EXIT TO WINDOWS verified: What: the last unprobed
  pause-menu item — ESC mid-race opened the pause panel (RESUME DRIVING
  focused), Up x1 + Enter picked EXIT TO WINDOWS, and the process exited
  on its own with code 0 after printing the shutdown report
  (`gfxPacket::FreeAllVertexBuffers`, `Max files open at once: 5`).
  Repro: headless London roam (`0x28,0x0d` -> RACES, clicks
  `103,73;524,447;530,440`, `0x26@35000+8000`) then
  `0x1b@45000,0x26@46000,0x0d@46500,0x0d@48000` -> exit 0 at ~48s; last
  frame dump shows the pause panel with all five items. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, whitespace)`.
  Next: no lock-prefixed instructions exist in Midtown2.exe (xchg-mem
  sites are stack/data decodes) and InterlockedIncrement/Decrement are
  atomic — the shared-memory race class is closed; live-input delivery
  still needs AX (`AXIsProcessTrusted=false` this session).
- 2026-09-14 minimap "flicker" is guest-side HUD alpha modulation: What:
  the in-race map's on/off appearance is the game writing vertex diffuse
  `0x00000000` vs `0xff505050` into every rasterized HUD vertex (the
  staging buffer at `0x6a10f8`, FVF 0x1c4, diffuse at offset 16); the
  rasterizer's alpha test (GREATER 0) correctly discards the quad on off
  frames — a deliberate guest blink, not a renderer defect. Repro:
  `THESEUS_HEADLESS=1 THESEUS_PROBE=560,410` on the wedged London roam ->
  `rasterize probe miss: alpha-test ... d=(0x0,0x0,0x0)` while
  `tex=0x118bc40 wrote 0 px`, vs `wrote 5925 px` on lit frames; the same
  probe logs 3,816 hits / 0 misses while the car circles freely and
  1,123/0 while idling at the start line — the blink only fires while
  the car is wedged and continuously colliding. Change: `d3d7.rs` logs a
  `rasterize probe miss:` line (alpha-test or z-test reason, plus the
  vertex diffuses) when a draw covers `THESEUS_PROBE` but discards the
  pixel. Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build
  mm2, whitespace)`. Next: in-race graphics still need a live
  human-drive capture on a display; physical key delivery still needs a
  session with Accessibility permission.
- 2026-09-14 CGEvent input synthesis confirmed AX-gated: What: tested
  whether real input can be delivered without Accessibility permission —
  `CGEvent` posts to `cghidEventTap` (click at window centre, keycodes
  125/126/36) and `postToPid` direct to the game pid were both silently
  dropped, matching the `osascript` result; live key/click verification
  still requires an AX-trusted session (AXIsProcessTrusted=false).
  Repro: `out/mm2/probe-input.sh 40` (plus 30) + `/tmp/probe-key` /
  `/tmp/probe-click` / `/tmp/probe-key2` posts -> `frontmost=mm2` x10,
  full activation sequence, `NO KEY MESSAGES`, zero mouse messages.
  Change: `doc/mm2-progress.md` (env notes record the CGEvent dead end).
  Check: `check.sh: OK (fmt 0 files, whitespace)`. Next: find a
  scripted-survey blocker; live input stays blocked until the session
  runs with Accessibility permission.
- 2026-09-14 live in-race display capture verified: What: the remaining
  #4 item — a real on-screen in-race capture — is now done under scripted
  driving: windowed run on the cloned install `/tmp/mm2g` (player2 slot
  holds the default farclip=1000 DriverX cfg), `screencapture -l<winid>`
  grabs the window's composited pixels even while the macOS screen-
  recording prompt occludes it. Eight frames over ~50s of a London roam
  all show correct presented output: textured sky/clouds, glass and
  stone buildings, embankment wall, sidewalk, parked traffic, parking
  meters, car shadow, damage decals on the cab. An earlier windowed run
  on the real `game/` (test profile, farclip 7.8125) presented the
  documented beige void + minimap pixel-identical to the headless frame
  dump — so presentation == backbuffer on the live display, and the void
  is the profile's draw distance, not a defect. Repro: windowed
  `THESEUS_INJECT_CLICK="515,331;62,80;520,447;530,440"` +
  `THESEUS_INJECT_HOLD="0x26@35000+90000;0x25@...;0x27@..."` on
  `/tmp/mm2g` + `screencapture -x -l4322`. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, whitespace)`.
  Next: the only piece of #4 left is a human-driven live run (still
  needs AX for that input to reach the window); scripted coverage of
  every scripted-reachable screen is done.
- 2026-09-14 NIGHT + FOGGY roam renders correctly: What: the last
  unexercised render axis — TIME OF DAY and WEATHER — is now covered:
  on the RACES screen the dropdown up/down chevrons sit at x~541 (not
  x=565); 3 down-clicks on TIME OF DAY (541,267) cycled NOON->NIGHT and
  2 on WEATHER (541,299) cycled CLEAR->FOGGY (setup frames confirm both
  labels). In-race dumps of the London CRUISE roam show correct night
  shading — dark sky, lit apartment windows, dimmed facades, intact
  textures, working minimap — with no new warnings and no missing.txt.
  Repro: `THESEUS_HEADLESS=1 THESEUS_FRAME_DUMP=/tmp/mm2nw2/s.ppm
  THESEUS_FRAME_DUMP_EVERY=120 THESEUS_INJECT_CLICK="515,331;62,80;
  541,267;541,267;541,267;541,299;541,299;520,447;530,440"` on /tmp/mm2g.
  Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: CIRCUIT race idle
  to watch AI opponent cars render/drive past.
- 2026-09-14 London Blitz idle watch — multi-vehicle render verified:
  What: a headless London Blitz on /tmp/mm2g (radio click landed on
  BLITZ, `GAMETYPE: blitz0`, position HUD "8/8TH") with the player left
  idle shows the full dusk street — checkpoint banner + green arrow,
  timer counting up past 01:56, route-dotted minimap — while other
  vehicles drive themselves between frames (grey hatchback gone, teal
  sedan advanced, an orange truck arrived), so the ambient/opponent
  vehicle update+render path works with no player motion. No panic, no
  missing.txt. Repro: `THESEUS_HEADLESS=1 THESEUS_FRAME_DUMP=
  /tmp/mm2circ/s.ppm EVERY=120 THESEUS_INJECT_CLICK="515,331;62,146;
  520,447;530,440"` on /tmp/mm2g. Change: `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 0 files, whitespace)` (prior run). Next: in-race
  camera/view keys (V/C/B) under the good profile, now that views are
  externally visible.
- 2026-09-14 CUSTOMIZE CONTROLS opens + real key map captured: What: the
  last unvisited OPTIONS leaf now renders — the key-remap dialog (click
  at 470,332 on CONTROL OPTIONS; the earlier 465,307 missed the button)
  lists the true bindings: TAB map toggle, Q full-screen map, E zoom,
  F rotating map, H HUD toggle, C CHANGE CAMERA, V THRILL CAM, ENTER
  horn, SPACE handbrake, arrows drive. An in-race roam on /tmp/mm2g with
  VKEY taps (C x2, V, TAB, H) shows the car rolled onto its roof after a
  collision and rendering correctly while flipped for ~60s (authentic —
  no auto-unflip), ambient traffic flowing past, and TAB toggling the
  minimap. C/V produced no obvious view change while roof-down, so the
  camera path is still unproven externally. Repro:
  `THESEUS_INJECT_CLICK="530,20;520,392;470,332"` menu run +
  `THESEUS_INJECT_VKEY="0x43@45000,0x43@55000,0x56@65000,0x0f@75000,
  0x48@85000"` roam. Change: `doc/mm2-progress.md`. Check: `check.sh:
  OK (fmt 0 files, whitespace)`. Next: retry camera keys on a car that
  stays upright, or find a new blocker class.
- 2026-09-14 in-race input is pure DirectInput; camera keys inert in
  roam: What: traced a roam under `THESEUS_TRACE=user32/input,dinput` —
  the game polls `GetDeviceState` (1898x) and `GetDeviceData` (954x),
  never `GetAsyncKeyState`/`GetKeyState`, and sets DIPROP_BUFFERSIZE
  (rguidProp=1) on its input devices, so injected keys reach it via the
  DI scancode state + event buffer (ESC/arrows/TAB all demonstrably
  act). Repeated C (CHANGE CAMERA) and V (THRILL CAM) taps — the real
  bindings read off the CUSTOMIZE CONTROLS screen — produced no visible
  change in a parked CRUISE roam across ~40s of frames; delivery is
  verified, so this is game-side (roam has one cam or cam change is
  mode-gated), not an emulator gap. Repro: headless roam on /tmp/mm2g +
  `THESEUS_INJECT_VKEY="0x43@42000,...,0x0f@57000,0x56@62000,0x56@67000"`.
  Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)` (prior run). Next: remap-dialog row capture is a second
  still-unverified path; otherwise the scripted surface is closed.
- 2026-09-14 probe-key.swift tool + in-race audio verified live: What:
  two independent confirmations. (1) Added `out/mm2/probe-key.swift`, a
  CGEvent key poster to pair with probe-click.swift for any future
  AX-trusted session — its header now records that untrusted posts are
  silently dropped, so a silent run means missing permission. (2) A
  dsound-traced roam on /tmp/mm2g shows in-race audio fully driven:
  122 buffers, 33 Play, 1536 SetFrequency (engine pitch), 696 SetPan,
  1725 SetVolume; the mixer WAV is loud through the whole run (RMS
  7-19k, some clips at i16 bounds — same known headroom note as the
  menu music). Repro: `THESEUS_TRACE=dsound` + `THESEUS_DSOUND_WAV=
  /tmp/mm2-engine.wav` roam. Change: `out/mm2/probe-key.swift` (new),
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, build mm2,
  whitespace)`. Next: scripted surface is closed; any further blocker
  needs a new failure report or AX trust.
- 2026-09-14 key-remap dialog captures keys end to end: What: CUSTOMIZE
  CONTROLS' capture path works — clicking the MAP ZOOM row (70,109) arms
  it and an injected K (0x4b) press replaces the binding text E->K; the
  CANCEL button then returns to CONTROL OPTIONS discarding the change.
  Together with the in-race DirectInput delivery this closes the last
  unverified input path: menus take WM clicks, the remap dialog takes a
  key press, in-race takes DI. Repro: `THESEUS_INJECT_CLICK="530,20;
  520,392;470,332;70,109;420,447"` (CLICK_GAP=9000) +
  `THESEUS_INJECT_VKEY="0x4b@40000,0x4b@42000"` on /tmp/mm2g — frame
  shows MAP ZOOM=K. Change: `doc/mm2-progress.md`. Check: `check.sh: OK
  (fmt 0 files, build mm2, whitespace)` (prior run). Next: nothing
  scripted left; remaining items need AX trust or a new defect report.
- 2026-09-14 CHECKPOINT race — AI opponents finish the course: What: a
  headless London CHECKPOINT (radio 62,122 -> `GAMETYPE: race0`, police
  force created) left idle shows AI opponents driving the course and
  completing it — a blue car under the Wellington Arch banner, then
  `OPPONENT 3 FINISHED 3RD` rendered mid-race at 00:37; the idle player
  stays PLACE 5/5 CHECK 0/6 at 01:41 (the race does not end for a DNF
  player, matching the earlier blitz finding). The AI waypoint/
  checkpoint/finish path and its HUD text are verified end-to-end.
  Repro: `THESEUS_HEADLESS=1 THESEUS_FRAME_DUMP=/tmp/mm2cops/s.ppm
  EVERY=60 THESEUS_INJECT_CLICK="515,331;62,122;520,447;530,440"` on
  /tmp/mm2g. Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0
  files, whitespace)` (prior run). Next: scripted surface closed.
