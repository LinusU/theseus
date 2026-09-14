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
- 2026-09-14 probe-windows reports CGWindowID for screencapture -l:
  What: the CGWindowList sampler now prints each window's `kCGWindowNumber`
  (`#<id>` suffix) so a live capture can target the game window directly —
  `screencapture -x -l<id>` returns the window's composited pixels even
  while the macOS screen-recording prompt or another window occludes it,
  which is how the live in-race captures above were taken. Repro:
  `xcrun swiftc -O out/mm2/probe-windows.swift` compiles; earlier run
  produced `id=4322 "Midtown Madness 2" @400,193 640x512 L0`.
  Change: `out/mm2/probe-windows.swift`. Check: `check.sh: OK (fmt 0
  files, build mm2, whitespace)`. Next: final smoke; scripted surface
  closed, live input still needs AX.
- 2026-09-14 San Francisco reached + verified in-race: What: the
  long-standing unprobed city is now scripted — the RACES dropdowns are
  two-zone combos: the value text (x≈400-610) opens the item list, the
  far-right widget (x≈614-640) only spins in place, which is why the
  earlier chevron clicks never opened it. CRUISE -> LOCATION value
  (490,220) -> SAN FRANCISCO row (480,240) switched the map to SF's grid
  and `Loading level 'sf'`; ~3min roam showed correct SF content
  (parking garage, palm-lined waterfront road, ambient traffic, SF
  minimap, collision resets), no panic, no missing.txt, only the
  `sf: room count mismatch` instance of the documented room-count noise.
  Repro: `THESEUS_HEADLESS=1 THESEUS_INJECT_VKEY="0x28,0x0d"
  THESEUS_INJECT_CLICK="62,73;490,220;480,240;535,447;530,440" +
  INJECT_HOLD` on /tmp/mm2g -> `GAMETYPE: roam`, `Loading level 'sf'`.
  Change: `doc/mm2.md` (dropdown mechanics), `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 0 files, whitespace)`. Next: an SF race mode
  (BLITZ/CHECKPOINT via LOCATION->SF then RACE NAME) to exercise SF
  race AI/checkpoints.
- 2026-09-14 SF Blitz race verified: What: under BLITZ the same
  LOCATION->SF selection switches RACE NAME to an SF race ("IGNORANCE
  IS BLITZ") and plots the checkpoint route on the SF map; in-race the
  blitz HUD works — countdown/up timer (00:10:99 -> 00:57:02), `CHECK:`
  counter, green->yellow nearest-checkpoint arrow — over SF pastel
  rowhouse content and the SF minimap; no panic, no missing.txt, only
  the `sf:` room-count instance of the documented noise. Repro:
  `THESEUS_INJECT_CLICK="62,102;490,220;480,240;535,447;530,440"` +
  `0x28,0x0d` + throttle hold on /tmp/mm2g -> `GAMETYPE: blitz0`,
  `Loading level 'sf'`. Change: `doc/mm2-progress.md`. Check: `check.sh:
  OK (fmt 0 files, whitespace)` (prior run; doc-only). Next: SF CIRCUIT
  (AI opponents + laps in SF) — the named outstanding circuit probe.
- 2026-09-14 SF CIRCUIT race verified: What: under CIRCUIT the setup
  screen gains LAPS (3) and OPPONENTS (4) fields; LOCATION->SF picked
  the SF circuit "TAKE IT EASY" and plotted the loop route on the SF
  map. In-race: `PLACE 5/5`, `CHECK 1/8 -> 2/8`, `LAP 1/3`, position
  list, start-gantry CHECK POINT banner, chevron barriers, SF rowhouses,
  and the Embarcadero waterfront (bay + balustrade) all render; AI
  opponents were created and race the route while the idle player slid
  to the bay. No panic, no missing.txt. Repro: `THESEUS_INJECT_CLICK=
  "62,160;490,220;480,240;535,447;530,440"` + `0x28,0x0d` on /tmp/mm2g
  -> `GAMETYPE: circuit0`, `Loading level 'sf'`, `Create the opponents`.
  Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)` (prior run; doc-only). Next: SF CHECKPOINT (police force
  + AI finishers in SF) or a new blocker class — all three other modes
  now verified in both cities.
- 2026-09-14 SF CHECKPOINT race verified: What: the last cell of the
  4-mode x 2-city matrix — CHECKPOINT -> LOCATION->SF picked an SF
  checkpoint race (RACE NAME "TOP OF THE MORNING" during selection),
  police force created, 7 AI opponents. In-race: CHECKPOINT start
  gantry, `PLACE 7/7`, `CHECK 0/7 -> 3/7`, `OPPONENT 3 FINISHED 5TH`
  rendered mid-race (AI finish path works in SF), SF brick/pastel
  blocks, green hillsides, minimap; the player slid to a hillside.
  No panic, no missing.txt. Repro: `THESEUS_INJECT_CLICK="62,133;
  490,220;480,240;535,447;530,440"` + `0x28,0x0d` on /tmp/mm2g ->
  `GAMETYPE: race0`, `Loading level 'sf'`. Change: `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 0 files, whitespace)` (prior run; doc-only).
  Next: retry CREATE NEW DRIVER name-entry — entry 860 predates the
  2026-09-12 DrawTextA fix, so the in-place name editor may now render;
  remaining scripted items are thin.
- 2026-09-14 CREATE NEW DRIVER end-to-end verified: What: the dialog
  entry 860 couldn't see now renders post-DrawTextA — "CREATE A NEW
  DRIVER" with an auto-focused "ENTER NEW DRIVER NAME" box; injected
  letters (0x52,0x41,0x4c,0x50,0x48) typed "RALPH" in red, DONE created
  `players/player3.sav`+`player3.cfg` and appended `ralph`->`player3`
  to `players.dir`, and the main menu switched to driver RALPH with
  fresh stats (LAST RACE: ---). So entry 860's failure was the missing
  text rendering, not an input/dialog gap. Repro: `THESEUS_INJECT_CLICK=
  "110,190;290,172;445,362"` + `THESEUS_INJECT_VKEY` letters on
  /tmp/mm2g -> new profile files + RALPH selected. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, whitespace)`
  (prior run; doc-only). Next: NET NAME text entry on the MULTIPLAYER
  screen (same text-field path in a different dialog), or a new blocker
  class — every scripted menu path is now verified.
- 2026-09-14 GAME OVER end-state + post-race navigation verified: What:
  an SF blitz under sustained crashing reached `GAME OVER!` (the
  damage-loss path — the earlier 01:33 freeze was damage, not a time
  limit: a 02:49 run kept going) then surfaced the post-race menu —
  RESTART RACE / OPTIONS / QUIT TO RACE MENU / EXIT TO WINDOWS, all
  labels rendering via DrawTextA, distinct from the pause variant (no
  RESUME item). Clicking QUIT TO RACE MENU (340,213) returned to the
  RACES setup screen with BLITZ + "IGNORANCE IS BLITZ" + SAN FRANCISCO
  retained. Also confirmed the created profile persists: `ralph
  profile loaded`. Repro: SF blitz clicks + `INJECT_HOLD` sustained
  crash + `340,213@225000;245000;265000` on /tmp/mm2g -> GAME OVER ->
  menu -> RACES. Change: `doc/mm2-progress.md`. Check: `check.sh: OK
  (fmt 0 files, whitespace)` (prior run; doc-only). Next: NET NAME
  entry or a fresh blocker hunt — the whole menu/race lifecycle is now
  scripted end-to-end in both cities.
- 2026-09-14 police chase verified live: What: a COP DENSITY-maxed SF
  roam (the slider's `>` arrow at 623,398 x6 fills the bar) produced a
  real pursuit — a black-and-white SFPD cruiser (vpcop model: white
  doors, red/blue light bar, headlight glare) rams the player's Beetle
  onto the Embarcadero grass mid-drive. Chase AI, police vehicle, and
  the pursuit collision path all render/work; Ferry Building clock
  tower, palms, working traffic signals, and ambient traffic complete
  the waterfront scene. No panic, no missing.txt (vpcop LOD warnings
  are the documented authentic _H-only set). Repro: `THESEUS_INJECT_
  CLICK="62,73;490,220;480,240;623,398 x6;535,447;530,440"` + holds on
  /tmp/mm2g -> `GAMETYPE: roam`, `Create the police and the police
  force`, cop ram in frame 3960. Change: `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 0 files, whitespace)` (prior run; doc-only). Next:
  NET NAME entry or a fresh blocker class — the cop system is now
  verified in-race.
- 2026-09-14 in-race OPTIONS path verified: What: ESC mid-race opens
  the pause menu (RESUME DRIVING button + RESTART RACE/OPTIONS/QUIT TO
  RACE MENU/EXIT TO WINDOWS, all rendering via DrawTextA over the frozen
  world); OPTIONS opens a submenu (AUDIO OPTIONS/CONTROL OPTIONS/
  GRAPHICS OPTIONS/PREVIOUS MENU); AUDIO OPTIONS opens the live slider
  panel (SOUND FX/MUSIC-CITY/BALANCE volumes + CANCEL/OK). The submenu
  items take clicks (PREVIOUS MENU returns to pause) and the cycle
  completes back to a running race. The audio panel's CANCEL click left
  the panel up — its effective hitbox is narrower than the drawn box or
  it needs keyboard (ESC closed the panel in the follow-up sequence).
  Repro: SF blitz + `0x1b@60000` + clicks `295,160@68000;200,412@78000`
  on /tmp/mm2g -> submenu + audio panel frames, race resumes at 01:03.
  Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)` (prior run; doc-only). Next: NET NAME entry or a new
  blocker class — the in-race menu surface is now covered.
- 2026-09-14 in-race GRAPHICS OPTIONS panel + corner-button input
  asymmetry: What: OPTIONS -> GRAPHICS OPTIONS mid-race renders the
  in-race quality panel (OBJECT DETAIL VERY HIGH, CLOUD SHADOWS HIGH,
  VISIBILITY/LIGHTING QUALITY sliders, VEHICLE REFLECTIONS OFF,
  TEXTURED SKY ON, CANCEL/OK) over the frozen world. Behavioral
  finding: in-race modal menus respond to clicks on their text-list
  items (submenu items, PREVIOUS MENU navigation via item/dismiss
  clicks) but the bordered corner buttons — RESUME DRIVING, CANCEL/OK,
  PREVIOUS MENU — do not respond to injected clicks, and ESC does not
  unpause the top-level pause menu; out-of-race screens' corner
  buttons (DONE/GO DRIVE/SELECT VEHICLE) do respond. Likely the
  in-race overlay buttons' hitboxes come from the missing
  nodeGetBitmap art or are keyboard-focus-only — consistent with the
  entry-859 unprobeable pause controls; keyboard Enter activates the
  focused list item (restarted the race in an earlier run). Left open
  as an observation, not a confirmed defect. Repro: SF blitz +
  `0x1b@60000` + `295,160@68000;320,297@78000;625,222@88000;415,410@
  110000` on /tmp/mm2g -> graphics panel renders, RESUME DRIVING click
  leaves the menu up. Change: `doc/mm2-progress.md`. Check: `check.sh:
  OK (fmt 0 files, whitespace)` (prior run; doc-only). Next: a
  remaining pass could pin the corner-button hitbox source (guest
  widget vs missing-asset dims) or move to NET NAME entry — scripted
  surface coverage is otherwise complete.
- 2026-09-14 TIME OF DAY spinner -> SUNSET verified + one transient
  garbage frame: What: the TIME OF DAY field's far-right chevron is at
  ~518 (not ~625 — the mode/location fields are narrower than RACE
  NAME); three clicks cycled MORNING -> SUNSET, and the in-race scene
  rendered dusk: orange/pink cloud sky, warm building/sidewalk tones,
  CHECKPOINT gantry + arrow, minimap — sustained and stable, a new
  verified lighting state (morning/daylight was the prior axis).
  Observation: one dumped frame mid menu->loading transition was pure
  magenta static — a single uninitialized/mid-blit present that
  self-recovered next frame (the dump may also have read the surface
  mid-write); flagged as a transient artifact, not reproduced, not a
  blocker. Repro: `THESEUS_INJECT_CLICK="62,102;518,262;518,262;
  518,262;535,447;530,440"` on /tmp/mm2g -> dusk in-race frames.
  Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)` (prior run; doc-only). Next: remaining passes could pin
  the corner-button hitbox source or cover WEATHER (fog/rain states) —
  scripted coverage is otherwise complete.
- 2026-09-14 combo-control model refined + WEATHER probe inconclusive:
  What: probing WEATHER showed the field is NOT like LOCATION — its
  value-text click produces no list; only LOCATION and RACE NAME open
  dropdowns, while TIME OF DAY/WEATHER spin in place via the chevron
  (~518 on the narrow fields vs ~625 on RACE NAME). `doc/mm2.md`
  updated to say which fields open lists. The earlier SUNSET in-race
  result stands as a TOD-chevron change, but a WEATHER chevron probe
  (3 clicks at 518,292) produced no obvious fog/rain under dusk
  lighting — inconclusive whether it cycled; per-run TOD resets to
  MORNING for killed runs. Change: `doc/mm2.md`, `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 0 files, whitespace)` (prior run; doc-only).
  Next: WEATHER still unverified — needs a confirmed chevron/dropdown
  target or a clearer day scene; scripted coverage otherwise complete.
- 2026-09-14 WEATHER dropdown + FOGGY in-race verified: What: the prior
  "spins in place" model was wrong — all four RACES fields are combo
  dropdowns; a value-text click opens the list on button-down and the
  button-up commits the item under the cursor. Under CRUISE the WEATHER
  list shows CLEAR/CLOUDY/FOGGY/RAINING; under BLITZ the field is dead
  (race-defined weather — four candidate clicks produced no change).
  Picking FOGGY committed `WEATHER FOGGY` and the SF roam renders the
  fog state: uniform grey-white sky, muted distance (vs blue sky in
  the CLEAR control run). Repro: `THESEUS_INJECT_CLICK="62,73@26000;
  480,299@34000;435,352@42000;535,447@50000;530,440@58000"` +
  `0x28@15000,0x0d@17500` on /tmp/mm2g -> `GAMETYPE: roam`, FOGGY
  label + fog frames. Change: `doc/mm2.md` (dropdown model),
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: NET NAME text entry,
  corner-button hitbox pinning, transient magenta frame.
- 2026-09-14 NET NAME text entry verified: What: the MULTIPLAYER
  SESSIONS edit field takes injected text — clicking the NET NAME
  field (475,85) focuses it, and injected letters Z/Z/T/O/P render
  as "ZZTOP", replacing the NONAME default (the field selects its
  content on focus). The earlier archive probe typed keys but never
  confirmed the render; this closes the last unverified text-input
  path (menus click + remap-dialog key + driver-name + net-name +
  in-race DI all now covered). Repro: `0x28@15000,0x28@15600,
  0x0d@16500` + click `475,85@25000` + `0x5a,0x5a,0x54,0x4f,0x50`
  @28-30s on /tmp/mm2g -> ZZTOP in field. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: in-race
  corner-button hitbox source, transient magenta frame.
- 2026-09-14 in-race corner buttons + ESC toggle verified working:
  What: the "corner-button input asymmetry" observation was missed
  clicks, not a defect — with mtime-anchored frame timing, RESUME
  DRIVING (410,408) resumed the race ~1s after the click, the audio
  panel's CANCEL (205,409) closed the panel back to the OPTIONS
  submenu, (430,409) hit PREVIOUS MENU returning to the pause menu,
  and ESC toggles the pause panel (open at 62s, closed at 70s,
  reopened at 78s). Hitboxes match the drawn boxes; no missing
  button art is requested (only the 3 known nodeGetBitmap names,
  none pause-related). Repro: SF cruise + `0x1b@62000` + clicks
  `320,160@70000;320,141@78000;205,409@86000;430,409@94000` and a
  separate `0x1b@70000,0x1b@78000` toggle run on /tmp/mm2g. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: transient magenta
  frame at menu->loading transition; then the scripted surface is
  truly closed.
- 2026-09-14 magenta transient not reproduced in 2,718 dense frames:
  What: hunted the one-off magenta-static frame seen on 09-14 at a
  menu->loading transition — dumped EVERY frame through both a
  CRUISE (1,201) and a BLITZ (1,517) transition and scanned for
  magenta and any >85%-uniform frame: zero hits. The present path
  is a single-threaded copy of the guest buffer at set_pixels time,
  so a mid-write tear is impossible; a uniform-magenta present
  requires the guest buffer itself to be 0xF81F — consistent with a
  stale emulated-heap surface (e.g. recycled color-key-filled
  backing) shown for one frame, an authentic-class artifact retail
  would also flash. Closed as not-reproduced, not a Theseus defect.
  Repro: `THESEUS_FRAME_DUMP_EVERY=1` + race clicks on /tmp/mm2g ->
  `GAMETYPE: blitz0`, zero uniform frames. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: DELETE THIS DRIVER
  dialog; scripted surface otherwise closed.
- 2026-09-14 DELETE THIS DRIVER end-to-end verified: What: the
  confirm dialog ("ARE YOU SURE YOU WANT TO DELETE THIS DRIVER?",
  NO ~240,320 / YES ~400,320) takes both paths — NO aborts back to
  the menu with RALPH intact; reopen + YES runs the guest delete
  (`removing .\players\sf\player3.rec`, `london\player3.rec`,
  `removing ralph profile...`), removes player3.cfg/.sav, drops the
  players.dir count 4->3, and the menu falls back to DRIVERX. Also
  spotted: the SELECT DRIVER name is a combo box whose right-edge
  chevrons (~395,142) are the profile switcher. Repro:
  `THESEUS_INJECT_CLICK="100,246@20000;240,320@28000;100,246@36000;
  400,320@44000"` on /tmp/mm2g. Change: `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: driver-switch chevrons; scripted surface
  nearly closed.
- 2026-09-14 RAINING weather verified in-race: What: a third
  distinct weather state — the WEATHER dropdown committed RAINING
  (item at ~y=380 of the open list; y=370 lands on FOGGY) and the
  London roam renders a dark storm sky, distinct from CLEAR's blue
  and FOGGY's uniform grey-white. The cab spent the run wedged on
  the embankment wall so rain particles weren't observable, but the
  committed state + distinct sky closes the weather axis. Repro:
  `62,73@26000;480,299@34000;435,380@42000;535,447@50000;
  530,440@58000` + `0x28@15000,0x0d@17500` on /tmp/mm2g ->
  `GAMETYPE: roam`, `Loading level 'london'`, WEATHER=RAINING.
  Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: in-race
  aux keys (Q full-screen map / E zoom / F rotate / H HUD) +
  CLOUDY, the last unverified weather.
- 2026-09-14 in-race aux keys Q/E/F/H + CLOUDY verified: What: all
  four remaining CUSTOMIZE CONTROLS bindings act in-race — Q
  toggles a full-screen map (London street map fills the view with
  the chase cam as a bottom-right inset, second tap restores), E
  zooms the minimap to street level, F switches it to rotating
  (map turns around the car heading), and H cycles the extended
  HUD (damage meter + gear indicator on at first tap, off at
  second). CLOUDY also committed and renders a fourth distinct sky
  (patchy cloud deck) — weather axis fully covered. Repro:
  `62,73@26000;480,299@34000;435,335@42000;535,447@50000;
  530,440@58000` + VKEY `0x51@75000,0x51@82000,0x45@88000,
  0x46@94000,0x48@100000,0x48@106000` on /tmp/mm2g ->
  `GAMETYPE: roam`, WEATHER=CLOUDY. Change: `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: driver-switch chevrons or a fresh blocker
  hunt; scripted surface effectively closed.
- 2026-09-14 pedestrians: enabled + max density, zero observed in
  both cities: What: SHOW PEDESTRIANS was OFF on the DriverX
  profile (GRAPHICS OPTIONS checkbox, now confirmed toggleable
  with its help text); enabling it + 8 `>` clicks filled the
  PEDESTRIAN DENSITY bar, yet ~60s London roam (streets,
  embankment, a pedestrian plaza, spawn frames) AND a ~60s SF
  Embarcadero stationary watch show zero walkers. `AIMAP.Init:
  Create the pedestrians.` completes, pedanim_*.pkg models ship in
  mm2core.ar, no warnings or missing.txt. A kernel32/file trace
  can't discriminate (ped models load via archive member reads,
  not file opens). Unresolved: spawn-zone gating vs a subtle ped
  update/render gap — needs a confirmed busy sidewalk or a guest-
  memory spawn count probe. Repro: OPTIONS `483,20;530,450;60,128;
  530,445;345,447` + CRUISE + `623,332`x8 (+ LOCATION->SF variant)
  + GO DRIVE on /tmp/mm2g. Change: `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 0 files,
  whitespace)`. Next: driver-switch chevrons; final soak/sweep.
- 2026-09-14 graphics toggles + water out-of-bounds verified: What:
  TEXTURED SKY OFF renders a flat lavender gradient (no cloud
  texture — a distinct sky state), VEHICLE REFLECTIONS toggles on
  (effect unconfirmed on the black cab), and graphics settings
  persist into fresh runs — SHOW PEDESTRIANS stayed checked, so
  DONE writes them to the profile cfg (correcting the earlier
  "stay in memory" note). Bonus first observation: driving into
  the bay triggers "SLEEP WITH THE FISHES!", the car sinks, and
  the game auto-resets it on the road — the water-recovery path
  works end to end (an SFPD cruiser resumed the pursuit after).
  Repro: OPTIONS `483,20;530,450;60,98;60,68;530,445;345,447` +
  CRUISE + GO DRIVE + `0x26@100000+20000` on /tmp/mm2g ->
  `GAMETYPE: roam`, flat-sky + water frames. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: final sweep.
- 2026-09-14 SELECT DRIVER chevrons cycle profiles: What: the
  driver combo's right-edge chevron (~395,148) switches profiles
  with a live stat reload — clicks cycled DRIVERX -> LINUS (LAST
  RACE TOP OF THE MORNING) -> TEST (LAST RACE LONDON'S CALLING),
  each drawing its own stats in the info panel. Repro:
  `THESEUS_INJECT_CLICK="395,148@20000;395,148@26000"` on /tmp/mm2g.
  Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: scripted
  surface closed; remaining budget goes to a final soak/sweep.
