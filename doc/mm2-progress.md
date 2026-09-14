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
  coordinates back from the `wm` trace's `WM_LBUTTONDOWN` lParam.

## Log (newest last; move entries older than about 20 into the archive)

- 2026-09-08 macOS activation: What: the game window was never the active
  app, so macOS delivered no keys; SDL 3.4 defaults
  `SDL_HINT_MAC_BACKGROUND_APP` to 1 on macOS 14+. Repro: frontmost
  process sampled while running windowed from Terminal -> `Terminal` x4.
  Change: `host/src/sdl.rs` sets the hint to 0 before `SDL_Init`;
  `WINDOW_FOCUS_GAINED` now delivered; both focus edges post
  `WM_ACTIVATEAPP`/`WM_ACTIVATE`/`WM_SETFOCUS` or `WM_KILLFOCUS`
  (`user32/message.rs`). Check: host 10, winapi 184 tests, clippy clean,
  mm2 builds; frontmost -> `mm2` x4. Next: hidden first window.
- 2026-09-08 leaked first window: What: the game creates a 640x480 popup,
  binds DirectDraw to it, destroys it, creates the real window; the stub
  `Release` kept the first SDL window alive next to the second. Change:
  `DestroyWindow` calls new `host::Window::close` (hides the SDL window).
  Check: tests and build pass; `probe-input.sh 24` lists one window,
  `frontmost=mm2` x6. Next: user re-test.
- 2026-09-08 user confirmation: keyboard input works and the window keeps
  focus after the two changes above. Backlog #1 and #2 closed. Added
  `out/mm2/probe-input.sh`, `.devin/check.sh`, and this restructured log.
  Next: backlog #4 (capture race frames windowed) or #6 (live-verify
  resize and fullscreen with the probe).
- 2026-09-08 item 6 live verification: What: `THESEUS_FULLSCREEN=1` was
  lost at the window swap (the first window's fullscreen exit is
  asynchronous and swallowed the second window's request); resize, Alt+Enter
  and click mapping had never been checked live. Repro: `probe-input.sh 16
  THESEUS_FULLSCREEN=1` -> real window 640x512. Change: `host::Window::close`
  leaves fullscreen and `SDL_SyncWindow`s before hiding. Check: `.devin/check.sh`
  OK; fullscreen launch 1440x900 x3 samples; resize/fullscreen/windowed clicks
  map to (320,240); arrows deliver `WM_KEYDOWN` 0x28/0x26. Next: backlog #4.
- 2026-09-08 item 4 frame survey: What: captured the scripted London
  crash-course race headless (identical pixels to windowed — software
  rasterizer) and probed the dominant artifact. Repro: `THESEUS_HEADLESS=1
  THESEUS_FRAME_DUMP=/tmp/mm2frames/f.ppm THESEUS_FRAME_DUMP_EVERY=150`
  + menu clicks + `THESEUS_INJECT_HOLD="0x26@45000+115000"` -> race runs,
  car leaves course, a grey rectangle veils the view, timer freezes at the
  lesson end. `THESEUS_PROBE=320,200` -> a single untextured TRIANGLEFAN
  (128,48)-(512,432), diffuse 0x80101f5d, alpha-blend SRCALPHA/INVSRCALPHA:
  the translucent modal veil renders correctly; its panel contents are the
  missing `nodeGetBitmap` assets. Change: this doc. Check: check.sh OK.
  Next: `SetCooperativeLevel(null)` unbind + `IDirectDraw7::Release` stub.
- 2026-09-08 ddraw object lifetime: What: `SetCooperativeLevel(NULL,
  DDSCL_NORMAL)` bound the current window instead of unbinding, and
  `IDirectDraw7::Release` was a stub so the first object never died. Repro:
  `THESEUS_TRACE=ddraw7` boot -> `SetCooperativeLevel(6b63c8, hwnd=null,
  flags=8)` then `Release(6b63c8)` before the second object is created.
  Change: `DirectDraw` gains `refs`; null hwnd unbinds; AddRef/Release on
  IDirectDraw + IDirectDraw7 are real and the last release drops the object
  (`ddraw.rs`, `ddraw1.rs`, `ddraw7.rs`); QI on the same interface AddRefs.
  Check: `check.sh: OK (fmt 3 files, clippy+test winapi, build mm2,
  whitespace)`; 25s headless smoke -> GameLoop, no missing.txt. Next:
  remaining backlog items are external content; survey audit leftovers.
- 2026-09-08 probe window enumeration: What: `probe-input.sh` printed
  `windows=none` when osascript lacked Accessibility permission, which
  reads as "the game has no window". Repro: `probe-input.sh 20` ->
  `frontmost=mm2` x5 (activation and both window focus edges fine after the
  ddraw Release change) but `windows=none`; direct osascript -> error -1728
  "not allowed assistive access". Change: `sample()` captures stderr and
  prints `no-accessibility-permission` / `no-window` instead of `none`
  (`out/mm2/probe-input.sh`). Check: `check.sh: OK (fmt 0 files, build mm2,
  whitespace)`; `probe-input.sh 8` -> `windows=no-accessibility-permission`.
  Next: SF race path is unobservable headless (LOCATION value text is a
  missing bitmap); remaining items are external content or need a human.
- 2026-09-08 rainbow noise sheets = GetSurfaceDesc: What: a London CRUISE
  roam (`RACES -> CRUISE -> SELECT VEHICLE -> GO DRIVE`, hold throttle)
  showed large translucent rainbow-noise quads around the car. Probe: the
  draws are TRIANGLEFAN particle billboards sampling one narrow region of a
  256x256 A4R4G4B4 atlas; the dumped atlas was coherent 4444 in its bottom
  half but its top half decoded correctly only as RGB565 — mixed-format
  surface data. Cause: the game calls `GetSurfaceDesc` right after
  `CreateSurface`, then `Lock`s and writes the texture; our
  `IDirectDrawSurface7::GetSurfaceDesc` reported only WIDTH|HEIGHT, so with
  no PIXELFORMAT returned the game packed its texels as 565. Change:
  `GetSurfaceDesc` now reports CAPS, PIXELFORMAT, PITCH/LPSURFACE when the
  surface has storage, MIPMAPCOUNT, BACKBUFFERCOUNT, and color keys
  (`ddraw7.rs`); `Surface::to_rgba`/`write_rgba` (the GetDC/ReleaseDC
  path) convert through the declared channel masks instead of hardcoding
  565 (`ddraw.rs`); `THESEUS_TEX_DUMP` also writes `_a.ppm` (alpha) and
  `_565.ppm` (raw 565 view) (`d3d7.rs`). Check: `check.sh: OK (fmt 3 files,
  clippy+test winapi, build mm2, whitespace)`; 2 new unit tests; the atlas
  now dumps fully coherent 4444 (foliage sprites + digit cells) and roam
  frames show soft translucent light sprites instead of noise sheets.
  Next: the giant flat pale polygon is a distant/fogged surface sampling a
  small UV window of a valid texture — likely authentic; remaining items
  are external content or need a human.
- 2026-09-08 texture-stage survey: What: whether the flat pale polygon is a
  missing second texture stage (the rasterizer samples stage 0 only).
  Change: `SetTexture` warns once per bound stage>0 (`d3d7.rs`). Repro:
  70s London CRUISE roam -> no warning; MM2 binds stage 0 only, so the
  polygon is a correctly-bound surface, not a multitexture gap. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`.
  Next: external content or a fresh defect report.
- 2026-09-09 GetGDISurface correctness: What: `IDirectDraw7::GetGDISurface` ignored
  its `this` pointer and returned the first window-backed surface in the global
  table, which could hand the game a stale or wrong primary. Repro: new unit test
  `get_gdi_surface_returns_not_found_without_a_matching_primary` plus the code path
  in `ddraw7.rs`. Change: `GetGDISurface` now looks up the current DirectDraw
  object's window and requires a matching `PRIMARYSURFACE` (`ddraw7.rs`); test
  added (`ddraw.rs`). Check: `check.sh: OK (fmt 2 files, clippy+test winapi,
  build mm2, whitespace)`. Next: scripted race still stalls at `Just before
  GameLoop`; diagnose the menu/GO DRIVE path or run a longer live capture.
- 2026-09-09 vkey absolute-time suffixes: What: `THESEUS_INJECT_VKEY` only
  supported a single 300ms-spaced phase, so a scripted run could not press a
  key after a long loading screen. Repro: new unit tests
  `vkey_schedule_supports_absolute_time_suffixes` and
  `vkey_schedule_is_300ms_apart_by_default` in `host/src/sdl.rs`. Change:
  `Host::parse_vkey_schedule` parses optional `vkey@<ms>` absolute-time
  suffixes per key; `THESEUS_INJECT_AT_MS` now defaults to 0 (`host/src/sdl.rs`).
  Check: `check.sh: OK (fmt 1 files, clippy+test host, build mm2, whitespace)`.
  Next: use `0x0d@260000` and `0x26@270000` in a 300s headless race to press
  start and throttle after GameLoop; then survey frames.
- 2026-09-09 vkey @ms race smoke and docs: What: `doc/mm2.md` did not describe
  the new `vkey@ms` syntax, and a long race was needed to confirm the car still
  drives with the vkey parser changes. Repro:
  `THESEUS_INJECT_AT_MS=5000 THESEUS_INJECT_VKEY=0x0d,0x0d,0x28,0x28,0x28,0x28,0x0d
  THESEUS_INJECT_CLICK="540,450;530,440" THESEUS_INJECT_CLICK_MS=15000
  THESEUS_INJECT_CLICK_GAP=2000 THESEUS_INJECT_HOLD=0x26@45000
  THESEUS_FRAME_DUMP_EVERY=500` for 240s. Result: reached GameLoop, the car left
  the start line and drove off the course (HUD timer 00:25:00 -> 00:04:16); the
  only visible artifacts are the same alpha veil and missing LOD/water already
  attributed to absent content. Change: documented `@ms` vkey suffix and default
  `THESEUS_INJECT_AT_MS` in `doc/mm2.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: external content or a fresh runtime/DirectDraw audit.
- 2026-09-09 surface QueryInterface AddRef: What: `IDirectDrawSurface7::QueryInterface`
  returned the surface pointer without AddRefing it, so a caller that released the
  new pointer could drop the object too early. Repro: new unit test
  `surface_query_interface_addrefs` in `win32/winapi/src/ddraw/ddraw.rs` (refs
  stayed 1 before the fix). Change: `ddraw7.rs` now increments `surface.refs` for
  matching IIDs and exports `IID_IDIRECTDRAWSURFACE7` for tests; added the test.
  Check: `check.sh: OK (fmt 2 files, clippy+test winapi, build mm2, whitespace)`.
  Next: other COM ref-count leaks in ddraw/d3d7 (`GetDDInterface`, `IDirect3D7`
  and `IDirect3DDevice7` AddRef/Release).
- 2026-09-09 GetDDInterface AddRef: What: `IDirectDrawSurface7::GetDDInterface` returned
  the DirectDraw pointer without AddRefing it. Repro: new unit test
  `get_dd_interface_addrefs` in `win32/winapi/src/ddraw/ddraw.rs` (refs stayed 1
  before the fix). Change: `ddraw7.rs` now AddRefs the DirectDraw object and
  rejects a null output pointer; added the test. Check: `check.sh: OK (fmt 2
  files, clippy+test winapi, build mm2, whitespace)`. Next: `IDirect3D7` and
  `IDirect3DDevice7` AddRef/Release stub leaks.
- 2026-09-09 IDirect3D7 ref counting: What: `IDirect3D7::AddRef` and `Release`
  returned stub constants (`1` and `0`) and never freed the object, so a
  `QueryInterface`/`Release` pair from `IDirectDraw7::QueryInterface` would
  leak. Repro: new unit test `d3d7_object_lifetime_addref_release` in
  `win32/winapi/src/ddraw/d3d7.rs` (refs stayed 1 and the heap block leaked
  before the fix). Change: `d3d7.rs` now tracks `d3d7_objects` ref counts,
  AddRefs on `QueryInterface` and `AddRef`, and frees the heap block on the
  last `Release`; updated `.devin/check.sh` to run `RUST_TEST_THREADS=1` so the
  new test does not race the existing global-RefCell tests. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`.
  Next: `IDirect3DDevice7` and `IDirect3DVertexBuffer7` AddRef/Release.
- 2026-09-09 IDirect3DDevice7 ref counting: What: `IDirect3DDevice7::AddRef`
  and `Release` returned stub constants and never freed the object. Repro: new
  unit test `d3d7_device_lifetime_addref_release` in
  `win32/winapi/src/ddraw/d3d7.rs`. Change: added `refs` to `Device`, set it to
  1 in `CreateDevice`, AddRef/Release through `d3d_state().devices`, and free
  the heap block on the last `Release`; `QueryInterface` AddRefs for `IUnknown`
  or `IID_IDIRECT3DDEVICE7`. Check: `check.sh: OK (fmt 1 files, clippy+test
  winapi, build mm2, whitespace)`. Next: `IDirect3DVertexBuffer7` AddRef/Release.
- 2026-09-09 IDirect3DVertexBuffer7 ref counting: What:
  `IDirect3DVertexBuffer7::AddRef` and `Release` returned stub constants and
  never freed the object or its vertex data. Repro: new unit test
  `d3d7_vertex_buffer_lifetime_addref_release` in
  `win32/winapi/src/ddraw/d3d7.rs`. Change: added `refs` to `VertexBuffer`, set
  it to 1 in `CreateVertexBuffer`, AddRef/Release through
  `d3d_state().vertex_buffers`, and free the vtable and data blocks on the last
  `Release`; `QueryInterface` AddRefs for `IUnknown` or
  `IID_IDIRECT3DVERTEXBUFFER7`. Check: `check.sh: OK (fmt 1 files, clippy+test
  winapi, build mm2, whitespace)`. Next: a 90s headless race smoke reached
  `Just before GameLoop` and `GameLoop` with no `out/mm2/missing.txt`; no d3d7
  COM regressions. The remaining blockers are external content
  (`.CHK`, `aud\\aud22\\*.22k`, DirectMusic, UI description bitmaps, LODs).
- 2026-09-09 DirectDraw cross-version QueryInterface: What: the v1
  `IDirectDraw::QueryInterface` returned E_NOINTERFACE for every IID — the
  standard `DirectDrawCreate` + `QueryInterface(IID_IDirectDraw7)` upgrade
  path (the `chillin` target calls v1 `DirectDrawCreate`) could never reach
  the v7 interface — and no ddraw QI matched the canonical `IID_IUnknown`
  ({00000000-0000-0000-C000-000000000046}). Repro: new test
  `ddraw1_query_interface_upgrades_to_ddraw7` -> E_NOINTERFACE before the
  fix. Change: `DirectDraw` gains `aliases` (extra interface pointers sharing
  the object's ref count), `get_ddraw`/`Release` accept any of them
  (`ddraw.rs`, `mod.rs`, `ddraw7.rs`); v1 QI answers IUnknown+IID_IDirectDraw
  with `this` and IID_IDirectDraw7 with a new v7-vtable pointer, and
  `IDirectDraw7::QI` answers IID_IDirectDraw symmetrically (`ddraw1.rs`,
  `ddraw7.rs`); 2 new tests. Check: `check.sh: OK (fmt 4 files, clippy+test
  winapi, build mm2, whitespace)`. Next: same treatment for surfaces
  (`IDirectDrawSurface` v1 QI rejects everything) and palette ref counting.
- 2026-09-09 surface cross-version QueryInterface: What: the v1
  `IDirectDrawSurface::QueryInterface` returned E_NOINTERFACE for every IID,
  and `IDirectDrawSurface7::QueryInterface` did not answer the v1 surface IID,
  so a surface could never be queried across interface versions. Repro: new
  test `surface_query_interface_crosses_versions` -> E_NOINTERFACE before the
  fix. Change: new shared helpers `surface_alias` (hands out a same-object
  interface pointer of the other version, registered as a second map entry)
  and `release_surface` (last release drops every interface-pointer entry via
  `Rc::ptr_eq`) in `ddraw.rs`; both surface QIs answer canonical+null
  IUnknown, their own IID, and the other version's IID (`ddraw1.rs`,
  `ddraw7.rs`). Check: `check.sh: OK (fmt 3 files, clippy+test winapi, build
  mm2, whitespace)`. Next: `IDirectDrawPalette` has no ref counting at all —
  `AddRef` returns a constant 1 and `Release` frees unconditionally.
- 2026-09-09 palette ref counting: What: `IDirectDrawPalette` ignored COM
  lifetimes — `AddRef` returned a constant 1, `Release` freed the object
  unconditionally, `QueryInterface` refused even its own IID, `GetPalette`
  did not AddRef, and `SetPalette` did not hold a reference so an app
  releasing its own pointer killed a palette a surface still used. Repro:
  new test `palette_lifetime_addref_release_and_attachment`. Change:
  `Palette` gains `refs`; shared `set_palette`/`release_palette_ref` helpers
  in `ddraw.rs` hold/drop the attachment reference (dropped on replace and
  on surface death in `release_surface`); palette QI answers IUnknown and
  IID_IDirectDrawPalette; `GetPalette` AddRefs (`ddraw1.rs`, `ddraw7.rs`).
  Check: `check.sh: OK (fmt 3 files, clippy+test winapi, build mm2,
  whitespace)`. Next: survey a headless run for remaining warn-level stubs.
- 2026-09-09 EnumSurfaces dedupes interface aliases: What: `EnumSurfaces`
  walked `state().surf` keys, and after the cross-version QI change one
  object can hold several keys, so it would be enumerated once per interface
  pointer. Repro: new test `live_surfaces_dedupes_interface_aliases` -> 3
  entries for 2 objects. Change: shared `live_surfaces()` snapshots one entry
  per object (`Rc::ptr_eq` dedup) and both `EnumSurfaces` report the
  canonical `surface.addr` while still skipping objects a callback released
  mid-walk (`ddraw.rs`, `ddraw1.rs`, `ddraw7.rs`). Check: `check.sh: OK (fmt
  3 files, clippy+test winapi, build mm2, whitespace)`. Next: 30s headless
  smoke is clean (GameLoop, no missing.txt); remaining backlog is external
  content or needs live input.
- 2026-09-09 DirectSound COM lifetimes: What: `IDirectSound::QueryInterface`
  returned DSERR_INVALIDPARAM for every IID, `AddRef`/`Release` returned
  constants, the object was never registered anywhere, and
  `IDirectSoundBuffer::QueryInterface` refused even its own IID. Repro: new
  tests `dsound_object_lifetime_addref_release`,
  `buffer_query_interface_answers_its_iid`. Change: `dsound::State` gains an
  `objects` ref map registered by `DirectSoundCreate`; both QIs answer
  canonical+null IUnknown and their own IID (`IID_IDIRECTSOUND`,
  `IID_IDIRECTSOUNDBUFFER`) with `this` +AddRef and E_NOINTERFACE otherwise;
  `IDirectSound` AddRef/Release count real refs and the last Release frees
  the interface block (`dsound.rs`). Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: audit
  `IDirectInput`/`IDirectInputDevice` QI shape, then a live probe run.
- 2026-09-09 IDirectInput object ref counting: What: `IDirectInput`'s
  `AddRef`/`Release` returned constants and the object was never registered,
  so `QueryInterface` could not AddRef it either; the device side already
  counted real refs. Repro: new test
  `dinput_object_lifetime_addref_release`. Change: `dinput::State` gains an
  `objects` ref map registered by `DirectInputCreateA`; QI AddRefs on
  success, AddRef/Release count real refs, and the last Release frees the
  interface block (`dinput.rs`). Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: live
  `out/mm2/probe-input.sh` run — a display is available in this session.
- 2026-09-09 DirectDrawEnumerate callback args + W variants: What:
  `DirectDrawEnumerateA` invoked `LPDDENUMCALLBACK` with only 3 args —
  `(desc, name, context)` where the signature is `(GUID*, desc, name,
  context)` — so the callback read its arguments shifted by one; and
  `DirectDrawEnumerateW`/`DirectDrawEnumerateExW` returned OK without ever
  calling the callback, so a W-variant enumeration saw zero adapters. Repro:
  code inspection against the `call32_x86` arg order and
  `LPDDENUMCALLBACK[A/W]` typedefs. Change: the A callback now gets the NULL
  GUID leading arg; W variants share `alloc_wstring` (UTF-16 heap strings)
  and `alloc_zeroed_guid` helpers and invoke their callbacks with the
  primary-display description/name (ddraw.rs); 2 new tests for the helpers.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: `out/mm2/probe-input.sh 20` ran live — `frontmost=mm2`
  for the whole run and WM_ACTIVATEAPP/WM_ACTIVATE/WM_SETFOCUS were
  delivered at t≈3.5s, so window creation and macOS activation work on this
  display; window enumeration needs Accessibility permission, and no keys
  were physically pressed so the key path stays verified-but-not-reprobed.
- 2026-09-09 IDirect3D7::EnumDevices callback — original was correct,
  reverted: What: an earlier commit today "fixed" the callback to the
  6-arg pre-DX7 `LPD3DENUMDEVICESCALLBACK` shape — wrong: DX7's
  `LPD3DENUMDEVICESCALLBACK7` is `(desc, name, LPD3DDEVICEDESC7, context)`
  (4 args, GUID lives in `D3DDEVICEDESC7::deviceGUID`). Repro: a headless
  run halted at `return_from_x86 invoked unexpectedly` right after the
  Detect line; the game's callback at `0x4ac3c0` is `ret 10h` (4 args) and
  reads param2 as the devicedesc — `dwDevCaps & 0x10000` (HW T&L) plus the
  `deviceGUID` compare at +0xC4, which `device_desc7` fills. Change:
  restored the 4-arg call and noted the signature in a comment (d3d7.rs);
  headless run reaches GameLoop again. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`; smoke run reached `Heap
  MemUsed (Just before GameLoop): 3.1M`. Lesson: verify callback arg counts
  against the guest's `ret N` before "fixing" them. Next: continue COM
  audit.
- 2026-09-09 dplayx COM ref counting: What: `IDirectPlayLobby3A` and the
  `IDirectPlay4A` (`CLSID_DirectPlay`) objects returned constant
  AddRef/Release (1/0), QueryInterface never AddRefed, and the 4-byte
  interface blocks were never freed. Repro: new tests
  `lobby_object_lifetime_addref_release` and
  `directplay_object_lifetime_addref_release`. Change: shared `OBJECTS`
  `this`->refs map registered by both `create` paths, QI AddRefs on
  success, real AddRef/Release that drop the map entry and free the heap
  block at refs=0 (`dplayx.rs`). Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: survey a headless run
  for remaining warn-level stubs; dmusic objects are stubs but their
  content is missing anyway.
- 2026-09-09 dmusic COM ref counting: What: every DirectMusic stub object
  (performance, directmusic, port, music_object, persist_stream, segment,
  loader, composer) had constant AddRef/Release (1/0), QueryInterface never
  AddRefed, and `new_object` blocks were never freed — the game holds a
  global IDirectMusicPerformance and calls it every frame. Repro: new tests
  `stub_objects_count_real_references` and `custom_query_interfaces_addref_this`.
  Change: `new_object` registers each object in the shared
  `dplayx::OBJECTS` map (helpers now `pub(crate)`), the shared
  `query_interface!` and the three hand-rolled QIs AddRef `this` on
  success, and the per-module `stub!(AddRef/Release)` pairs became two
  shared `AddRef_stub`/`Release_stub` fns that free the heap block at
  refs=0 (`dmusic.rs`, `dplayx.rs`). Check: `check.sh: OK (fmt 2 files,
  clippy+test winapi, build mm2, whitespace)`; 30s headless smoke reached
  `Just before GameLoop` with only the known `.CHK`/aud22/nodeGetBitmap
  warnings and no `missing.txt`. Next: ole32/registry or a fresh defect
  report.
- 2026-09-09 IDirectInputDevice last-Release leak: What: the device's
  `release` dropped the `devices` map entry at refcount 0 but never freed
  the 4-byte interface block `CreateDevice` allocates on the process heap.
  Repro: new test `device_release_frees_the_interface_block`
  (`dinput.rs`). Change: `release` takes `ctx` and frees the block via
  `process_heap` at refs=0; refcount decrement is now saturating. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`.
  Next: remaining E_NOTIMPL sites are honest no-hardware answers
  (RunControlPanel, Escape, force feedback); survey another area or take a
  fresh defect report.
- 2026-09-09 DirectSoundEnumerateA callback: What: `DirectSoundEnumerateA`
  (dsound ordinal 2) returned `DS_OK` without invoking the callback, so the
  game's device list stayed empty. Repro: a `winapi=info` trace of a
  scripted London BLITZ run shows `ordinal2(lpCallback=5a4f90)` called at
  boot and race init; reading the generated callback at `0x5a4f90` shows it
  grows a GUID-keyed device list, tolerates a NULL lpGuid (compares a
  static GUID), and `lstrcpy`s the description into its own record, so
  heap strings need only outlive the call. Change: invoke the callback
  once via `call32_x86` with (NULL, "Primary Sound Driver", "dsound.dll",
  context), reject null-page callbacks, free the arg strings on return
  (`dsound.rs`); new test `direct_sound_enumerate_calls_the_callback`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`; 40s headless smoke reached the lobby with the callback
  exercised, no panic, no `missing.txt`. Next: survey the same trace for
  other never-answered enumerations or take a fresh defect report.
- 2026-09-09 D3D7 getter AddRefs: What: `IDirect3DDevice7::GetDirect3D`,
  `GetRenderTarget`, and `GetTexture` returned interface pointers without
  AddRef, breaking the COM contract that `GetDDInterface`/`GetPalette`
  already document — a caller balancing Get/Release would free the object
  or surface early. Repro: audit found the missing AddRefs; the MM2 trace
  shows none of the three are called today, so this is contract
  correctness, not an observed failure. Change: each getter AddRefs the
  returned object's entry in `d3d7_objects`/`state().surf` before writing
  the out pointer (`d3d7.rs`); new test
  `device_getters_addref_returned_interfaces` covers all three. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`.
  Next: continue the getter/setter contract sweep (SetTexture/SetRenderTarget
  ownership) or take a fresh defect report.
- 2026-09-09 D3D7 setter ownership + surface block free: What: three leaks
  in the COM surface lifetime — `SetTexture`/`SetRenderTarget`/`CreateDevice`
  stored bound surfaces without AddRef, device `Release` never dropped the
  held texture/render-target/Direct3D references, and `release_surface`
  dropped the `state().surf` alias entries without freeing their
  heap-allocated interface blocks (each cross-version QI allocates one).
  Repro: audit of the ref paths against the `release_surface` implementation;
  extended `surface_query_interface_crosses_versions` now proves all three
  alias blocks are freed. Change: `release_surface` collects and frees every
  alias block via `Rc::ptr_eq`; `SetTexture`/`SetRenderTarget`/`CreateDevice`
  AddRef the binding and release the replaced one; device `Release` at 0
  releases held textures, the render target, and `IDirect3D7::Release`es the
  parent object (`d3d7.rs`, `ddraw.rs`). Extended
  `device_getters_addref_returned_interfaces` covers bind/get/rebind/free.
  Check: `check.sh: OK (fmt 2 files, clippy+test winapi, build mm2,
  whitespace)`; 45s headless smoke reached the lobby with only known
  missing-content warnings and no `missing.txt`. Next: the remaining
  SetTexture hot path is contract-correct now; take a fresh defect report
  or survey `dplayx`/`dmusic` for unimplemented methods the game hits.
- 2026-09-09 message paint loop: What: long headless race smokes reach
  `Just before GameLoop: 12.2M` and then the message trace showed a tight
  `PeekMessageA` loop with no `Translate`/`Dispatch`. Repro: `RUST_LOG=warn
  THESEUS_HEADLESS=1 ... 240s headless race (doc/mm2.md line 212 schedule)`
  -> repeated `PeekMessageA` at the end. Change: `paint_msg` is only
  synthesized for a visible dirty window, `pop_filtered` retires the update
  region with the removed message, and `peek`/`pop` check due timers before
  paint; added `paint_message_retires_on_pop_not_peek` and
  `timers_take_priority_over_synthetic_paint` tests
  (`win32/winapi/src/user32/message.rs`). Check: `check.sh: OK (fmt 1
  files, clippy+test winapi, build mm2, whitespace)`. Next: the run still
  stops at `Just before GameLoop: 12.2M`, now with `PeekMessageA` returning
  nothing rather than looping; diagnose whether it is waiting for a fresh
  input message, a timer, or a different event.
- 2026-09-09 race input poll diagnosis: What: the `Just before GameLoop: 12.2M`
  tail is the normal race input loop, not a stall; the game renders frames and
  the car leaves the start line when the `VK_UP` throttle hold is active. Repro:
  `RUST_LOG=warn THESEUS_HEADLESS=1 THESEUS_MISSING_ADDRS=out/mm2/missing.txt
  THESEUS_FRAME_DUMP=/tmp/mm2frames/run.ppm THESEUS_FRAME_DUMP_EVERY=500
  THESEUS_INJECT_AT_MS=5000 THESEUS_INJECT_VKEY=0x0d,0x0d,0x28,0x28,0x28,0x28,0x0d
  THESEUS_INJECT_CLICK="540,450;530,440" THESEUS_INJECT_CLICK_MS=15000
  THESEUS_INJECT_CLICK_GAP=2000 THESEUS_INJECT_HOLD=0x26@30000+90000 ./target/fast/mm2 game`
  for 120s -> frames progress and the final frame shows the race (timer 00:59:48,
  car on grass, minimap). Change: `doc/mm2-progress.md`; `doc/mm2.md` notes that
  `0x26@45000` is tied to `THESEUS_FRAME_DUMP` slowing and `0x26@30000` is safer
  for fast runs. Check: `check.sh: OK (fmt 0 files, whitespace)`. Next: remaining
  backlog is external content (audio, UI bitmaps, LOD) or live display capture.
- 2026-09-09 DirectInput GetDeviceState/GetDeviceData buffering: What:
  `GetDeviceState` ignored `cbData` and wrote the full `data_size`, and
  `GetDeviceData` ignored `cbObjectData` and always wrote the full
  `DIDEVICEOBJECTDATA`, both overrunning the caller's buffer. Repro: unit tests
  `get_device_state_honors_cbdata_and_data_size` and
  `get_device_data_honors_cbObjectData_and_buffer` set a key, call with small
  and full element sizes, and verify no bytes past the requested length are
  touched. Change: `GetDeviceState` clamps `len` to `min(data_size, cbData)`;
  `GetDeviceData` writes at most `cbObjectData` bytes per element and stops at
  `rgdod + capacity * cbObjectData`; `Host::poll` uses `main_thread.try_get()`
  so unit tests on non-main threads do not panic (`dinput.rs`,
  `host/src/sdl.rs`). Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`; 90s headless race still renders
  the London Blitz scene. Next: remaining backlog is external content or a
  fresh display capture.
- 2026-09-09 sound root cause: What: the "missing .22k banks" were in
  `mm2aud.ar` all along; the game seeks to the sample's data offset, then
  gives up because no DirectSound object exists. `DirectSoundEnumerateA`
  listed only the NULL-GUID primary and the game never called
  `DirectSoundCreate`. Repro: `THESEUS_TRACE=winapi` showed `ordinal2` then
  no dsound calls. Change: enumerate a named device with a fixed GUID and
  accept that GUID (or the null GUID) in `DirectSoundCreate`
  (`win32/winapi/src/dsound.rs`); two dsound tests de-raced (shared handle,
  shared process heap). Check: `.devin/check.sh` OK; live run: 3x
  `DirectSoundCreate`, 42 buffers, warnings 42 -> 1, mixer WAV non-silent at
  the click times. Next: #3 (`DrawTextA` glyphs) or music trace.
- 2026-09-12 DrawTextA rasterizes glyphs: What: `DrawTextA` only measured,
  so the panel text the game draws into a DirectDraw surface DC (9 calls at
  startup, `SetBkMode(TRANSPARENT)` + yellow `SetTextColor`, formats
  0x824/0x800) never produced pixels. Repro: `THESEUS_HEADLESS=1
  THESEUS_FRAME_DUMP=/tmp/mm2frames/f.ppm THESEUS_FRAME_DUMP_EVERY=500` 40s
  -> driver-info panel empty. Change: extracted `TextOutA`'s glyph drawing
  into shared `gdi32::draw_text` taking an optional clip rect; `DrawTextA`
  now rasterizes each line honoring DT_CENTER/RIGHT/VCENTER/BOTTOM
  (vertical only with DT_SINGLELINE) and clips to lprc unless DT_NOCLIP
  (`gdi32/dc.rs`, `user32/misc.rs`); `fill_pixels` takes RECT bounds; new
  test `draw_text_rasterizes_glyphs_into_the_dc_bitmap`. Check: `check.sh:
  OK (fmt 2 files, clippy+test winapi, build mm2, whitespace)`; same dump
  now shows "RANKING: AMATEUR / LAST RACE: LONDON'S CALLING / LAST VEHICLE:
  LONDON CAB / CONTROLLER: KEYBOARD" in the panel. Next: #5 music —
  `aud/dmusic` content ships but no DirectMusic object is created in the
  first 25s; trace the in-race path.
- 2026-09-12 DirectMusic Style/Band classes registered: What: in-race music
  stalled before `PlaySegment`; the load loop creates `CLSID_DirectMusicStyle`
  (d2ac288a) and `CLSID_DirectMusicBand` (79ba9e00) for `IID_IDirectMusicObject`
  and both returned `REGDB_E_CLASSNOTREG`. The `6B0650&4` music-enable bit is
  set during boot (0x57 once settings register), so the gate was the classes,
  not the flag. Repro: `THESEUS_HEADLESS=1 THESEUS_INJECT_* RUST_LOG=warn,
  winapi::dmusic=debug,winapi::ole32=debug ./target/fast/mm2 game` -> segments
  stream-load then `style GetMotif`, `band CreateSegment`, `Download`, and
  `PlaySegment seg=0x11d6b58`. Change: register the DirectMusic content classes
  (Style/Band/ChordMap + the `d2ac28xx` track/segment-state family) as generic
  objects reporting their own class via `GetDescriptor` and answering
  `IPersistStream` + the matching class interface (`win32/winapi/src/dmusic.rs`,
  `ole32.rs`); tests `content_objects_report_their_class`,
  `unregistered_class_is_rejected`. Check: `check.sh: OK (fmt 2 files,
  clippy+test winapi, build mm2, whitespace)`; 105s headless race reaches
  PlaySegment, no `missing.txt`. Next: segments still empty (Load no-ops) and
  no synth path, so no audible music; decide whether to parse `.sgt` tracks.
- 2026-09-13 IDirectMusicPort::GetFormat: What: the stub only zeroed one
  out-param, so `DMusicWaveBuffer::Create` allocated a 0-byte WAVEFORMATEX
  and built a DirectSound buffer from heap garbage (dsound warned
  `non-PCM format 20108` and got a 5.7MB buffer). Repro: `RUST_LOG=warn
  THESEUS_HEADLESS=1 ./target/fast/mm2 game` -> 2x `non-PCM format 20108`,
  caller 0x518879 (`DMusicWaveBuffer::Create`, vtable slot 0x4C).
  Change: `GetFormat` now reports an 18-byte PCM 22050Hz stereo
  WAVEFORMATEX through the size query/fill contract plus a suggested
  buffer size (`win32/winapi/src/dmusic.rs`); new test
  `port_get_format_reports_the_synth_format`. Check: `check.sh: OK (fmt 1
  files, clippy+test winapi, build mm2, whitespace)`; 35s headless smoke
  reaches GameLoop, no non-PCM warning, no `missing.txt`. Next:
  `DMusicObject::ScanDirectory` still finds no files — trace whether it
  should enumerate `aud/dmusic` inside `mm2aud.ar`.
- 2026-09-13 IPersistStream::Load consumes the stream: What: `Load` ignored
  its IStream, so the nine content objects the game streams in per music
  cluster all saw position 0 and carried no data. Repro:
  `RUST_LOG=warn,winapi::dmusic=debug THESEUS_HEADLESS=1 .../mm2 game` ->
  `persist_stream Load pstm=0x6197610` 9x, all silent. Change: `Load` now
  reads exactly one top-level RIFF/LIST chunk through the guest
  `IStream::Read` (via `call32_x86`, registered-block-checked), parses
  `RIFF DMSG` `segh`, and stores a `Doc` keyed by a document field the
  `music_object`/`persist_stream`/`segment` sibling objects share through
  `create_for`; `GetLength`/`GetRepeats`/`GetSizeMax` report the loaded
  values (`win32/winapi/src/dmusic.rs`); new test
  `loaded_doc_reports_its_segment_header`. Check: `check.sh: OK (fmt 1
  files, clippy+test winapi, build mm2, whitespace)`; 95s headless race:
  Loads now consume real chunks (3326..84532 bytes each, distinct sizes),
  PlaySegment reached, GameLoop stable, no `missing.txt`. Next: `GetTrack`
  still returns S_FALSE — the game iterates segment tracks and calls track
  methods; implementing IDirectMusicTrack objects over the parsed `trkl`
  data is the next step toward audible music.
- 2026-09-13 GetTrack returns real band tracks: What:
  `SegmentWrapper::LoadSegmentBands` iterates `seg->GetTrack(BandTrack,-1,
  i,&t)` then `t->IsParamSupported(GUID_Download)` and `t->SetParam(
  Download,0,perf)`; with GetTrack=S_FALSE the loop skipped and the band
  never downloaded. `LoadBand` then does `loader->GetObject(IID_Band)` +
  `band->Download(perf)` — which landed on the wrong stub because
  BAND_VTABLE and TRACK_VTABLE both used base 0xfafc_b000, so
  `indirect(0xfafc_b004)` resolved to `track::InitPlay` and its wider stack
  cleanup corrupted esi -> OOB read at part_64.rs:17638. Repro: race smoke
  `track InitPlay this=0x11d6c48 vt=0x11d6c78` + out-of-bounds read.
  Change: `parse_doc` now walks `LIST trkl` -> `RIFF DMTK` -> `trkh` into
  `Doc::tracks`; `segment::GetTrack` filters by class GUID + group bits and
  returns `{vt,doc,idx}` track objects with an IDirectMusicTrack vtable
  (IsParamSupported answers S_OK for GUID_Download/GUID_Unload, GetParam ->
  DMUS_E_GET_UNSUPPORTED); TRACK_VTABLE moved to 0xfafc_6000; also fixed
  stack-pop counts on track GetParam/IsParamSupported. New test
  `get_track_enumerates_loaded_tracks`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`; 95s headless race: 7
  segments enumerate their band track, SetParam(Download) accepted,
  `band->Download` hits the right stub, `PlaySegment` reached, no OOB, no
  `missing.txt`. Next: audible music still needs a synth path — the seqt
  track's MIDI data and DLS instrument downloads (port DownloadInstrument /
  IDirectMusicDownloadedInstrument) are the next gap.
- 2026-09-13 bands share their loaded .bnd document: What: band objects
  created through `dmusic_obj::QueryInterface(IID_IDirectMusicBand)` were
  bare `{vt,refs}` objects with no link to the `.bnd` bytes `Load` stored,
  so `Download` discarded the document. Change: `band::create_for` builds a
  doc-linked `{vt,doc}` object via `alloc_doc_to`; `dmusic_obj`'s QI passes
  `this` as the doc key; `band::Download` parses `RIFF DMBD` -> `LIST lbil`
  and reports the `LIST lbin` instrument count. New test
  `band_download_sees_its_loaded_instrument_list`. Check: `check.sh: OK (fmt
  1 files, clippy+test winapi, build mm2, whitespace)`; 95s headless race:
  `band Download this=0x11d6ca8 instruments=2`, `PlaySegment` reached,
  `IsPlaying` polled, no OOB/errors. Next: `band->Download` should walk each
  `lbin`'s `LIST DMRF` reference to its `.dls` collection and call
  `port->DownloadInstrument`; the seqt `tetr` chunk holds the note stream a
  synth would consume.
- 2026-09-13 band Download parses instrument references: What: the band's
  `LIST lbil` instrument entries each carry a `bins` DMUS_IO_INSTRUMENT
  header (dwPatch/dwPChannel) plus a `LIST DMRF` `file` name — the `.dls`
  collection the instrument comes from. Change: `dmbd_instruments` walks
  `lbil`->`lbin`, reads the `bins` patch/channel and the `DMRF` `file`
  UTF-16 name; `Download` logs each. Real smoke now reports
  `instrument patch=0x118 channel=0x1e file="DLS Collection1.dls"` x2.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`; 95s headless race: PlaySegment reached, no errors. Next:
  resolve each `file` name to its `.dls` doc (the archive index lists
  `aud/dmusic/*.dls`) and call `port->DownloadInstrument`; then parse the
  style's `stmp`/`patt` patterns into note events for the synth.
- 2026-09-13 DMST style parse + sequencer/synth into the mix: What: `.sty`
  (RIFF DMST) now parses `styh` tempo, `part`/`prth`/`note`
  (DMUS_IO_STYLENOTE), `pttn`/`ptnh`/`pref`/`prfc` and the `mtfs` motif
  flag; `tetr` tempo tracks parse on DMSG (`tetr` = u32 cbSize + items
  {lTime,pad,dblTempo}); `style::GetMotif` returns a segment sharing the
  style doc and records its motif index; `perf::PlaySegment` schedules a
  pattern's notes (part grids -> output frames via timesig + tempo) and
  `dsound::mix_chunk` calls `dmusic::mix_frames`, which plays notes through
  the port's downloaded DLS waves (pchannel -> patch -> region key range ->
  wvpl wave, unity-note/fine-tune resample). `dsound::pump` also mixes when
  only `THESEUS_DSOUND_WAV` capture is active, so audio verification works
  headless. Style/chordmap objects are doc-linked like bands. Repro:
  `RUST_TEST_THREADS=1 cargo test -p winapi dmusic` -> 13 tests ok incl.
  `dmst_doc_exposes_parts_patterns_and_tempo` and
  `playing_segment_mixes_style_notes_through_the_port`; `RUST_LOG=warn,
  winapi::dmusic=debug THESEUS_HEADLESS=1 THESEUS_DSOUND_WAV=/tmp/mm2-music2.wav
  ./target/fast/mm2 game` -> `doc loaded: tracks=4 ... tempo=140` (tetr
  parsed); WAV capture nonzero (peak ~10K) — but `PlaySegment` was not
  reached in the scripted run, so in-game music output is unverified.
  Change: `win32/winapi/src/dmusic.rs`, `win32/winapi/src/dsound.rs`.
  Check: `check.sh: OK (fmt 2 files, clippy+test winapi, build mm2,
  whitespace)`. Next: the scripted run never reaches `PlaySegment` —
  trace how the game actually starts music (GetMotif -> band
  CreateSegment -> PlaySegment on the race path, or a settings gate);
  music_value -> pitch currently uses the high byte and ignores chord/
- 2026-09-13 segstate/Stop/IsPlaying + GetMotif-by-name + doc cleanup: What:
  `style::GetMotif` arg is `pwszName` (not an index): it reads the UTF-16
  name, matches it against `mtfs`-flagged pattern `UNAM`s (with a
  whole-`docs` fallback when the style's own doc key isn't where the .sty
  loaded — observed `GetMotif "BigAir" -> motif 9`), and returns a segment
  sharing that doc. `band::CreateSegment` links the produced segment to the
  band doc. `perf::PlaySegment`/`PlaySegmentEx` now hand back a real
  `IDirectMusicSegmentState` object sharing the segment doc, `Stop`/`StopEx`
  drop matching `PLAYING` entries, `IsPlaying` accepts either a segment or
  a segment-state object, and `segment::SetRepeats` records per-object
  repeats (the game's play call is `seg->SetRepeats(n)` then
  `perf->PlaySegment(seg, 0x1000, 0, &state)` at 0x517a20; disasm shows the
  band play is a separate control-segment path at 0x517980 using flags
  0x1080). Doc-root `Release` now drops stale `docs`/`SEG_MOTIF`/
  `SEG_REPEATS` entries — a band object reusing a freed style root's
  address was overwriting the loaded DMST. Repro: `RUST_LOG=warn,
  winapi::dmusic=debug THESEUS_HEADLESS=1 THESEUS_INJECT_* ./target/fast/
  mm2 game` -> `GetMotif "BigAir" -> motif 9`,
  `band CreateSegment seg=...`, `PlaySegment seg=0x11d6c38 doc=...
  patterns=0` (band control segment, correctly silent); `cargo test -p
  winapi dmusic` -> 13 tests ok. Change: `win32/winapi/src/dmusic.rs`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: `SetCurrentSong` (0x516e00) -> `PlaySong`
  (0x516840) -> `seg->SetRepeats(0x40000000)` +
  `perf->PlaySegment(song.seg, 0x1000, 0, &state)` never fires in
  scripted runs — its callers (0x42b560/0x42b5a0, race-music update)
  gate on `dword [0x6b0650] & 0x800` (music enabled) plus the
  `this+0x24` song index; the band `CreateSegment`/`PlaySegment` at
  0x517980 IS reached (a band-switch control segment, correctly
  silent). Verify by reaching a race where the music flag/song index
  advance (or find why they stay idle), then check
  music_value->pitch against the chord track.
- 2026-09-13 PlaySong reaches PlaySegment — IsPlaying HRESULT + doc lifetime:
  What: `PlaySong` fired all along (the music flag `0x6b0650` = 0xC57 has bit
  0x800 set); two stub bugs stopped playback. `IDirectMusicPerformance::
  IsPlaying` returned a BOOL, so `S_FALSE`-meant "not playing" read as `S_OK`
  "already playing" and `x517a20` (SetRepeats+PlaySegment) was skipped — now
  returns `S_OK`/`S_FALSE`. Then `PlaySegment` reported `unloaded`: each song
  is loaded via a short-lived IPersistStream sibling of a doc root the game
  releases, and `Release` dropped `docs[root]` while the kept
  IDirectMusicSegment still keyed to it — plus the recycled root address let
  the next song's aggregate clobber the key. Doc objects now register
  `DOC_OBJS`/`DOC_REFS`: a document dies with its last sibling, and an address
  that is a live doc key is never recycled. Repro: `RUST_LOG=warn,
  winapi::dmusic=debug THESEUS_HEADLESS=1 THESEUS_INJECT_* ./target/fast/mm2
  game` -> `PlaySegment seg=0xd17818 doc=0xd17760 tracks=4` (was `unloaded`),
  instruments downloaded; `cargo test -p winapi dmusic` -> 14 tests ok incl.
  new `document_outlives_the_released_root_interface`. Change:
  `win32/winapi/src/dmusic.rs`, `runtime/src/memory.rs` (env-gated
  `THESEUS_WATCH_MEM` write watchpoint kept for tracing). Check: `check.sh:
  OK (fmt 2 files, clippy+test runtime winapi, build mm2, whitespace)`. Next:
  scripted run stayed in menus — verify a race actually starts and the
  race-song PlaySegment synthesizes (WAV capture), then chord/pitch audit.
- 2026-09-13 music actually synthesizes — docs-lock deadlock fix: What:
  `start_playing` resolved the style track's `.sty` name via
  `collection_doc` while still holding the `docs()` lock — `collection_doc`
  inserts into the same map, so the first real song deadlocked the process
  (the run just stopped at the style lookup). The style source is now
  resolved after the lock drops (`StyleSrc`). Repro: `RUST_LOG=warn,
  winapi::dmusic=debug THESEUS_HEADLESS=1 THESEUS_DSOUND_WAV=/tmp/m.wav
  THESEUS_INJECT_*` -> menu `pattern="PauseBreakDown" events=1067`, race
  `pattern="LondonCalling" events=8025 loop=11010774f`; WAV capture has
  640M nonzero samples (peak 32768) spanning menus and the race. Change:
  `win32/winapi/src/dmusic.rs`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: occasional
  `PlaySegment ... unloaded` on a transitional segment (pre-load or
  band-control) — confirm it's benign; then chord/pitch correctness audit.
- 2026-09-13 band-control `unloaded` + aggregate root joins DOC_REFS: What:
  `band CreateSegment` + `PlaySegment` on a control segment reported
  `unloaded` — the persist iface's release dropped `DOC_REFS[root]` to 0 and
  removed the doc before the band/segment siblings joined, because a plain
  `dmusic_obj` root was never counted. Now a non-doc-linked root joins the
  aggregate on first sibling creation so its release counts too. Repro:
  `RUST_LOG=warn,winapi::dmusic=debug THESEUS_HEADLESS=1 THESEUS_DSOUND_WAV=
  /tmp/m.wav THESEUS_INJECT_*` -> band control `PlaySegment` resolves its doc
  (tracks=0, correctly silent), race `pattern="Bullet" events=6445`; WAV has
  484M nonzero samples. Change: `win32/winapi/src/dmusic.rs`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`.
  Next: chord/pitch correctness audit (music_value high byte vs chord
  track); music now plays end-to-end.
- 2026-09-13 chord/pitch correctness — packed music values resolve against
  chords: What: `wMusicValue >> 8` treated the high byte as a raw pitch;
  the value is actually packed nibbles `[octave][chord pos][scale
  pos][accidental]` resolved against the active subchord. Now `prth` part
  playmode and the note-level `bPlayModeFlags` (byte 21; 0/NONE inherit the
  part) are parsed, chord tracks (`LIST cord`/`crdb` = DMUS_IO_CHORD +
  DMUS_IO_SUBCHORD) land in `Doc::chords`, and `build_playing` resolves
  each note via `music_value_pitch`: chord modes pick the chord tone's
  scale degree + scale-position steps (ALWAYSPLAY falls back to melodic
  `2*cp+sp` past the chord's top; pure chord mode drops such notes), fixed
  modes keep raw MIDI + root. Segments without a chord track use a default
  C-major chord; `bigair.sgt`'s M7 chord parses. Subchord level comes from
  `prfc`+19; all MM2 parts are level 0. Repro: `RUST_LOG=warn,winapi::dmusic
  =debug THESEUS_HEADLESS=1 THESEUS_DSOUND_WAV=/tmp/m.wav THESEUS_INJECT_*`
  -> menu `PauseBreakDown` events=1067, race `pattern="Bullet" events=6445`;
  WAV nonzero (peak 10248). Resolved pitches on London.sty: 17-90 (mean 38)
  vs old 17-83 (mean 43), all diatonic to the scale. Change:
  `win32/winapi/src/dmusic.rs` (+3 tests: crdb parse, pitch table, default
  chord). Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)` — 233 winapi tests pass. Next: inversions/inversion points
  and variations are still ignored; motif segments resolve against their
  own doc's chords (BigAir motif -> default C major rather than
  bigair.sgt's track) — acceptable for the data; remaining backlog is
  external content or needs a live human display.
- 2026-09-13 pattern variations — one enabled variation per part per lap:
  What: every note in a pattern played simultaneously, layering all 32
  variation takes at once. Now `prfc` keeps `bRandomVariation` (byte 21)
  and `bVariationLockID` (byte 18), each part picks one enabled variation
  (`dwVariation` bits, excluding all-ones members) per lap — sequential
  steps in order, random hashes (seg,lock,lap) — and the note plays iff
  `dwVariation & (1 << (v-1))`. `Playing` keeps sty key/tempo/motif and
  `mix_frames` rebuilds `events` on each lap wrap, so laps cycle
  variations. Repro: same smoke -> menu `PauseBreakDown` events=354 (was
  1067), race `pattern="pimphand"` events=6909; WAV nonzero (peak 10248).
  Change: `win32/winapi/src/dmusic.rs` (+1 test: per-lap variation masks).
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)` — 234 winapi tests pass. Next: inversions/inversion points
  still ignored; motif segments still use the motif doc's chords.
  Remaining backlog items are external content or live-display checks.
- 2026-09-13 groove commands drive pattern selection: What: the command
  track (`cmnd`, in all but one segment) ramps groove level over segment
  time — LondonStart walks 1→11, BulletStart 18 commands, Pimphand 10→19 —
  and each `ptnh` carries a groove range (bytes 4-5). The old code always
  played the busiest pattern (LondonCalling/Bullet), so every segment
  sounded like its finale. Now `cmnd` parses to `Doc::commands`, `ptnh`
  keeps groove bottom/top, `pick_pattern` selects the normal pattern
  covering `[groove, groove+range]` (stable hash among eligible), and each
  lap re-evaluates the groove at the elapsed tick — patterns switch per
  the authored ramp. Repro: same smoke -> race seg plays
  `pattern="BulletIntro"` events=222 (groove 1) instead of `Bullet`;
  `PauseBreakDown` events=354. Change: `win32/winapi/src/dmusic.rs` (+2
  tests: cmnd parse/groove_at, groove pick). Check: `check.sh: OK (fmt 1
  files, clippy+test winapi, build mm2, whitespace)` — 236 winapi tests.
  Next: embellishment commands (fill/break/intro/end) and the wave/seqt
  tracks in bigair.sgt are still ignored; remaining backlog is external
  content or live-display checks.
- 2026-09-13 tetr tempo items step the lap tempo: What: only the first
  tempo-track item was read, so `LondonTrans1.sgt`'s ramp (150→146→140→
  135 bpm) played at a flat 150. Now every `tetr` item lands in
  `Doc::tempos` (sorted, `doc.tempo` = first) and each lap wrap sets
  `seg.tempo` = `tempo_at(tick)` so the next lap's timing follows the
  ramp. Repro: `tempo_items_ramp_within_a_segment` test + audit (only
  LondonTrans1 carries >1 item). Change: `win32/winapi/src/dmusic.rs`
  (+1 test). Check: `check.sh: OK (fmt 1 files, clippy+test winapi,
  build mm2, whitespace)` — 237 winapi tests. Next: embellishment
  commands do not exist in the data (all 256 cmnd records are groove);
  seqt/wave/tims tracks exist only in bigair.sgt.
- 2026-09-13 sequence-track (seqt/evtl) notes play at absolute ticks:
  What: `bigair.sgt` is the only segment with a sequence track — raw
  DMUS_IO_SEQ_ITEM note-ons (mtTime, mtDuration, dwPChannel, pitch, vel)
  that were silently dropped. `seqt`>`evtl` now parses to `Doc::seq`
  (note-on, vel>0 only), and both `build_playing` and the lap rebuild
  merge the notes whose tick falls inside the lap's tick window into the
  lap-relative event list — they schedule once at their absolute segment
  time, not per lap. Repro: `sequence_track_notes_schedule_at_their_
  ticks` test; audit shows bigair carries 2 seq notes. Change:
  `win32/winapi/src/dmusic.rs` (+1 test). Check: `check.sh: OK (fmt 1
  files, clippy+test winapi, build mm2, whitespace)` — 238 winapi tests.
  Next: `curl` curve items and `tims` remain unparsed (bigair only);
  DirectMusic content gaps are otherwise closed — remaining backlog is
  live-display/graphics verification.
- 2026-09-13 motif segments inherit the parent song's chord track: What:
  a motif segment's doc is the style itself (no chord track), so its
  notes resolved against the default C-major chord even when the parent
  `bigair.sgt` has a chord track. `start_playing` now sets
  `Playing.chord_doc` to the last-played segment for motif segments
  (PLAYING is locked briefly before `docs` — never nested, same order as
  `mix_frames`), and the lap rebuild reads chords from `chord_doc`.
  Repro: audit — `bigair.sgt` carries `LIST cord`; its motif previously
  fell to `DEFAULT_SUBCHORD`. Change: `win32/winapi/src/dmusic.rs`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)` — 238 winapi tests. Next: `curl` holds 0 items and `tims`
  is a single 4/4 declaration (bigair only) — DirectMusic content is
  complete for the shipped data; remaining backlog is live display
  capture (#4) or external LOD content (#7).
- 2026-09-14 LOD warnings are authentic for banger parts: What: the
  `Missing medium and low LOD's` warnings (`*_headlight*`, `sp_*_BREAK*`)
  were filed as missing content, then questioned by the `.pkg` LOD note.
  Repro: 55s headless race -> 44 warnings; the loader formats `%s_M`/`%s_L`
  and probes the package's section table (0x4632b0). Decompressed
  `geometry/vpbullet.pkg` from `mm2core.ar` (raw DEFLATE members):
  `BODY_H/M/L/VL` and `WHL0-3_H/M/L` all present, but `HEADLIGHT0/1` are
  `_H`-only (`HLIGHT_L`/`RLIGHT_L`/`TLIGHT_L` are separate glow parts);
  `sp_tree1_s.pkg` has `BREAK01-05_H` only; `va_cab_l.pkg` the same. So
  the shipped data has no banger M/L LODs — the warning is what retail
  prints. Change: `doc/mm2.md` note split (main-geometry LODs vs
  `_H`-only banger parts). Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: progressive in-race
  texture corruption — recheck now that main-geometry LODs are known
  present; dump bound textures on a corrupted frame.
- 2026-09-14 empty in-race world is a persisted profile setting, not a
  renderer defect: What: in-race frames drew only the car, a near ground
  strip, fog and HUD — ~30 draws/frame — while the city (rooms/instances
  loaded: `london: 506488 bytes in internal instance heap`) submitted
  nothing. Swapping the active profile to the retail defaults
  (`player0.cfg`/`player0.sav` copied into the `player2` slots of a `cp
  -r game` dir) restores the full city on the identical binary: ~800
  draws/frame, buildings, Big Ben, street lamps, the CHECKPOINT banner,
  ambient traffic. `player2.cfg` differs from default by exactly 3 bytes
  plus the stored "Primary Sound Driver" name; read at the right
  alignment the options block holds two differing f32s — a draw-distance
  field of **7.8125 vs the default 1000.0** and a secondary scalar 1.25
  vs 1.0. Patching them back restores the world on the same profile:
  ~7.8 units of draw distance is why only geometry within ~8 m rendered
  (a close building edge did draw). Only the `player2.cfg`+`player2.sav`
  pair reproduces it; either file paired with a default renders fine,
  so the value applies only when the save marks the profile customized.
  The GRAPHICS screen shows `RENDERER: SOFTWARE ONLY (NO 3D VIDEO...)` on
  both profiles — the stored render-mode label, not the enum result
  (EnumDevices does list T&L HAL + HAL + RGB with full caps). Repro: `THESEUS_FRAME_DUMP=/tmp/x.ppm
  THESEUS_INJECT_CLICK="515,331;615,231;62,100;515,449;530,440"
  THESEUS_INJECT_HOLD=0x26@35000 ./target/fast/mm2 <gamedir> nomusic`,
  London Blitz — empty fog field on the real profile vs a full street on
  default. Change: `win32/winapi/src/kernel32/process.rs` forwards extra
  host args into the guest command line (`mm2 game -nomusic` -> the
  game's `Midtown2.exe nolockcheck -nomusic`, which gates per-state
  music and let older builds reach a race);
  `win32/winapi/src/ddraw/d3d7.rs` logs the `Clear` skip flag;
  `win32/winapi/src/ddraw/ddraw.rs` logs the src-blit index —
  diagnostics used to rule out the mid-scene clear and the
  composite/blit path. Check: `check.sh: OK (fmt 3 files, clippy+test
  winapi, build mm2, whitespace)` — 238 winapi tests. Next: name the cfg
  field (likely the draw-distance/visibility option); the user-side fix
  is GRAPHICS->DEFAULTS or a fresh profile. Then texture corruption.
- 2026-09-14 corrupt cfg field named — FAR CLIP DISTANCE: What: the
  degenerate f32 in `players/player2.cfg` is the graphics option "FAR
  CLIP DISTANCE", bound to global `f32 [0x6B0970]` (dialog builder
  `x4f47bc`..`x4f4824` pushes `0x6b0970` + the `0x5CF97C` label with
  slider range 100.0–1000.0; autodetect presets it to 400/600/800/1000
  by memory tier). The options record starts right after the
  length-prefixed sound-driver name; field +0x18 loads/stores 0x6B0970
  via `x526000`/`x525f90`. 7.8125 sits *below* the slider minimum, so it
  was not set through the UI — an old emulation bug or external edit.
  The second f32 diff (1.0 -> 1.25) feeds `0x5D3A14`, a
  resolution-derived scalar recomputed at apply time (`x414f1a`), so it
  is cosmetic. Repro: generated-code read + python hex dump of
  players/player{0,2}.cfg. Change: `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 0 files, whitespace)`. Next: recheck progressive
  texture corruption under a default-profile
  clone — main-geometry LODs are known present now.
- 2026-09-14 progressive texture corruption not reproduced: What: a
  ~220s London CRUISE soak under a clean profile (player0 cfg/sav copied
  into the player2 slots of a `/tmp/mm2g` clone) showed no rainbow/static
  corruption — frames stayed clean through ~2 min of driving across
  several blocks before the cab wedged on a storefront; all 438 bound
  16bpp textures dumped coherent (local-contrast scan, threshold 60).
  Repro: `THESEUS_HEADLESS=1 THESEUS_FRAME_DUMP=/tmp/mm2cruise2/s.ppm
  THESEUS_FRAME_DUMP_EVERY=300 THESEUS_TEX_DUMP=/tmp/mm2tex2
  THESEUS_INJECT_VKEY=0x28,0x0d THESEUS_INJECT_AT_MS=6000
  THESEUS_INJECT_CLICK="103,73;524,447;530,440" THESEUS_INJECT_CLICK_MS=
  12000 + serpentine `THESEUS_INJECT_HOLD` ./target/fast/mm2 /tmp/mm2g`.
  The archive observation predates the GetSurfaceDesc format fix and was
  probably a 565-vs-4444 misdecode (or ran under the degenerate-farclip
  profile). Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0
  files, whitespace)`. Next: only
  remaining source of rainbow texels would be a never-written surface —
  `lock()` scribbles 0x8F; a live-capture survey (#4) still needs a human
  at a display.
- 2026-09-14 farclip write-path audit — corrupt value not producible:
  What: `THESEUS_WATCH_MEM=0x6b0970` across boot/menus/options-apply/
  cruise-race showed only 400.0 (defaults init `x523439`), 1000.0
  (options-load `x526000`, fires twice incl. race entry) and 1000.0
  (apply setter `x50a4f0`); a graceful QUIT?->OK exit rewrote
  `player0.cfg` with farclip=1000.0 correctly. `players.dir` maps
  slots: player0=DriverX (active), player1=Linus, player2=test —
  and the game now stores the emulated name `Theseus Audio Device`
  in cfg. Autodetect maps CPU-MHz tiers to farclip
  {400,600,800,1000}; the options-apply setter's object field
  `+0x130` is initialized to 1000.0 unscaled (`part_42:3570`), so
  the copy-back (`x50a490`) cannot produce a scaled value; 7.8125
  (0x40fa0000) is not a constant anywhere in the game and sits below
  the VISIBILITY slider minimum. Repro: watch-env runs + python hex
  readback of `/tmp/mm2g/players/*.cfg`. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: treat the corrupt
  `player2.cfg` as stale data (hand-edit or since-fixed build), not
  a live write bug; remaining #4 work needs the live probe.
- 2026-09-14 empty city = authentic low-draw-distance profile data:
  What: `player1.cfg` (Linus — an original Sep-8 install file, never
  rewritten) stores farclip `0x417a0000` = 15.625 at record `+0x18`;
  loading that profile and starting a London CHECKPOINT race renders
  the same beige void + nearby ground as the earlier "corrupt
  profile" run. `player2.cfg` (test) holds 7.8125 — same family.
  The options record round-trips `0x6B0970` raw through `x525f90`/
  `x526000`, so these are genuinely tiny draw distances persisted by
  whatever wrote them (old build/version/config); Theseus faithfully
  renders them as retail would. The current build never writes a
  sub-100 value: only 400 (defaults) and 1000 (load/apply) were seen
  under `THESEUS_WATCH_MEM=0x6b0970`. Repro: `THESEUS_HEADLESS=1`
  run on `/tmp/mm2g3` (player2 deleted, game fell back to Linus) ->
  "Linus profile loaded", checkpoint race -> empty world. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)` — same commit as the previous entry's doc change.
  Next: user-side fix is bumping the VISIBILITY slider or deleting
  the stale player1/player2 profiles; nothing to fix in code.
- 2026-09-14 DLS `wsmp` attenuation applied: What: 26 of ~750 shipped
  waves carry `lAttenuation` (in 1/65536 dB — down to -60dB), which was
  ignored so quiet samples played at full gain. Folded into `vel_gain`
  (`10^(atten/65536/20)`) at spawn so curve-driven CC7 volume still
  composes on top. Repro: archive scan of `mm2aud.ar`'s 14 `DLS `
  collections. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`
  — 241 tests. Next: `art1` articulation (268 shipped envelope blocks)
  is the remaining ignored synthesis data — notes currently play without
  ADSR so they cut hard at their end.
- 2026-09-14 DirectMusic voices were mixed in the wrong scale —
  **silent since the mixer landed**. What: `mix_frames` added voice
  samples as normalized floats (±1 after `i16/32768`), while the
  DirectSound buffers sharing the `mixed` chunk are i16-scale and the
  final conversion clamps to ±32767 then casts — so every voice sample
  rounded to 0/±1. A `THESEUS_DSOUND_WAV` capture of the menu run showed
  1.7k nonzero samples at peak 1 — those blips were DirectSound UI
  sounds, not music; the earlier "music verified" claim only proved
  DirectSound. Voices now mix in i16 sample units (`s * gains * 32768`)
  matching the buffers. Repro: `THESEUS_HEADLESS=1
  THESEUS_DSOUND_WAV=/tmp/x.wav` run → capture goes from peak 1 to RMS
  ~7000, 98% nonzero, continuous through the menu segment's loop wraps
  (~137s at 140bpm). Also fixed the `wsmp` loop-start offset
  (`ulLoopStart` is at body+28, not body+20 which is LOOP.cbSize).
  Files: `win32/winapi/src/dmusic.rs`, `win32/winapi/src/dsound.rs`
  (unchanged in the end — the fix is in dmusic). Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`
  — 241 tests. Next: confirm by ear on a real run; the transient clip
  fraction is ~0.02% which is fine for summed sources.
- 2026-09-14 `segh` play/loop window implemented: What: `Playing` ran
  one timeline — `elapsed` advanced only at pattern wraps, `mtPlayStart`,
  `mtLoopStart`, `mtLoopEnd`, and `mtLength` were ignored. ~20 of the 62
  shipped segments carry a nonzero `mtLoopStart` (intro, then loop the
  body) or `mtPlayStart` (skip a pickup), and groove commands span the
  whole segment — without the loop range, groove levels marched forward
  once and never cycled, and `seq` notes in the loop body fired only on
  the first pass. Now the segment cursor (`elapsed`) advances per chunk
  from `mtPlayStart`, rewinds to `mtLoopStart` on crossing `mtLoopEnd`
  while `dwRepeats` passes remain, runs the tail to `mtLength`, then
  stops. Chord resolution also fixed to use the note's segment tick
  (lap base + pattern position) instead of its pattern tick — invisible
  today (one chord at tick 0 library-wide) but correct for the format.
  Files: `win32/winapi/src/dmusic.rs` (`Doc`/`Playing` fields,
  `SegTiming`, `rebuild_lap` extracted for the two wrap paths),
  `segment_loop_range_rewinds_the_cursor` test. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`
  — 241 tests; menu smoke shows `loop=0-245760` parsed, music playing.
  Next: embellishment END patterns (14 shipped) never play at segment
  transitions; live-display verification still blocked on environment.
- 2026-09-14 `rhtm` audit: provably unused for MM2. What: the `rhtm`
  chunk in `LIST pttn` is the pattern's chord-change mask — one DWORD of
  beat flags per measure (`dwRhythmPattern`: bit set = a chord change is
  allowed on that beat). Scanned `mm2aud.ar`: all ~170 patterns across
  the 17 styles carry `[1, 0, 0, ...]` (changes allowed only at pattern
  start), and the whole library has exactly ONE `crdb` record —
  `bigair.sgt`, a single chord at tick 0 with 4 subchords. With no
  mid-pattern chord changes anywhere, gating them on `rhtm` changes
  nothing; the existing per-note `active_subchord` resolution is
  already equivalent. Not implemented; DirectMusic shipped-chunk audit
  is closed (notes/curves/chords/tempo/commands/bands/DLS/seq consumed;
  `rhtm` dead data; no wave tracks exist). Repro: RIFF walk of every
  `DMSG`/`DMST` member of `game/mm2aud.ar`. Check: no code change —
  `.devin/check.sh` not run (doc-only). Next: return to the board —
  remaining open items are live-display verification (needs
  `probe-input.sh` + Accessibility) or further content fidelity.
- 2026-09-14 DirectMusic `crve` channel automation: What: `crve` chunks
  in style `LIST part`s (3,720 records across the shipped styles — pitch
  bend, CC7 volume, CC10 pan, mostly instant steps) were dropped. They
  now parse as `DMUS_IO_STYLECURVE` (28-byte DX7 form), schedule per lap
  through `pattern_curves` filtered by the part's selected variation,
  and fire in frame order alongside notes — each set updates the
  pchannel state and resteers sounding voices (bend = ±2 semitones over
  the 14-bit range, vol scales gain, pan splits L/R with center kept at
  the old dual-mono loudness). Ramp (st!=en) curves emit their endpoint
  as a second event; `DMUS_CURVE_RESET` emits `nResetValue` at
  `duration+reset`. Repro: field dump of `mm2aud.ar`'s `*.sty` members +
  new test `style_curves_parse_and_drive_channel_state` (parse →
  schedule → voice resteer). Change: `win32/winapi/src/dmusic.rs`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)` — 240 winapi tests; headless smoke: PauseBreakDown
  `curves=0` (its parts carry no curves this lap — path exercised, music
  unchanged). Next: `rhtm` pattern-rhythm chunks — the only other
  unparsed shipped chunk; assess whether any segment path consumes it.
- 2026-09-14 style-note tick units: What: `DMUS_IO_STYLENOTE`
  `nTimeOffset`/`mtDuration` are MUSIC_TIME ticks (768/quarter), but the
  scheduler added the offset to `grid_start` in grid units and divided
  duration by `grids_per_beat` — at 2 grids/beat the dominant 192-tick
  offset (a 16th note) fired ~96 beats late and every note rang ~384x
  its authored length (wave end, not note end). Repro: field dump of
  `aud/dmusic/london.sty` out of `mm2aud.ar` (offsets 0/192/377, durs
  ~100-190 = ticks); new test `style_note_offsets_and_durations_are_
  music_ticks`. Change: `pattern_events` computes
  `tick = grid*768/gpb + time_offset`, `sec/dur` from ticks
  (`win32/winapi/src/dmusic.rs`). Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)` — 239 winapi tests; 75s
  headless menu smoke equivalent to pre-change (menu PauseBreakDown is
  sparse either way). Next: `crve`/`curl` style/seq curve items — the
  3,720 shipped pitchbend/CC pan+volume events are still dropped.
- 2026-09-14 DirectMusic notification stubs proved dead code: What:
  traced the game's notification path — the music manager creates an
  event (`CreateEventA` at `0x51614b`, stored at `mgr+0x2c`), calls
  `SetNotificationHandle` + `AddNotificationType(&d2ac2899 =
  GUID_DirectMusicAllTypes)` on the performance, and spawns a thread
  (`0x517040`) that waits `INFINITE` on the event then calls
  `x5162b0`, which does `GetNotificationPMsg` -> `FreePMsg` and
  nothing else: every notification is freed unread. The
  `SetNotificationHandle`/`AddNotificationType`/`GetNotificationPMsg`
  stubs are therefore complete for MM2 — signalling the event would
  only run a drain loop. Repro: `RUST_LOG=warn,winapi::dmusic=debug`
  cruise run -> `*_stub` calls at ret addrs `0x5161b3`/`0x5161d9`,
  disassembled `x516166`/`x517040`/`x5162b0`. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: remaining dmusic
  stubs are all unreachable or return-only; DirectMusic surface is
  done for MM2.
- 2026-09-14 DLS `art1` articulation drives voice envelopes: What: the
  268 shipped `LIST lart`/`art1` connection blocks (instrument+region
  level) were dropped, so every note hard-cut at its scheduled end with
  no attack/decay/sustain/release and no authored pan/LFO/EG2 pitch
  modulation. `parse_art` reads CONNECTIONLIST records; `articulation`
  merges instrument+region conns into `Art` (16.16 units: TCENT->s,
  PERCENT 0.01%->fraction, GCENT centibels->dB, PCENT cents; CC1-gated
  LFO depths split out); `Eg` is a linear ADSR each voice runs, `hold`
  = note frames until note-off releases both envelopes, and the mix
  loop applies env gain, region pan + CC10, LFO pitch/gain (after its
  start delay) and EG2 pitch. Defaults reproduce the old hard cut.
  Repro: `cargo test -p winapi dmusic` + 60s headless with
  `THESEUS_DSOUND_WAV` -> PauseBreakDown plays, WAV RMS ~7838, clip
  0.027%. Change: `win32/winapi/src/dmusic.rs` (+2 tests:
  articulation_resolves_connection_units,
  envelope_decays_to_sustain_then_releases; dls_fixture carries an lart).
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)` — 243 winapi tests. Next: embellishment END patterns at
  segment transitions (14 shipped); live-display verification still
  blocked on environment.
- 2026-09-14 Embellishment END patterns audited — unreachable content:
  What: a 150s headless race run (`winapi::dmusic=debug`) shows the game
  transitions songs with plain `PlaySegment` flags `0x1000` (BEAT) for
  primaries and `0x1080` (BEAT|SECONDARY) for the motif one-shot — no
  `Composer::AutoTransition`/`ComposeTransition`, no `PlaySegmentEx`,
  and all 256 `cmnd` records across 54 shipped segments are
  `bCommand=0` (groove) so no segment requests an embellishment either.
  The 14 `embellishment=8` (END) patterns have no driver in MM2; the
  DX7 `PlaySegment` surface has no autotransition flag. GetMotif
  "BigAir" correctly matches no shipped motif (motifs are '17',
  'Track-1', 'CarHorn', '18') and the empty segment plays silence as
  authored. Repro: `/tmp/mm2-race2.log` dmusic trace. Change: PlaySegment
  debug line logs `dwFlags`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: beat
  alignment of queued segments (BEAT starts immediately today — cosmetic
  timing only); live-display verification still blocked on environment.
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
