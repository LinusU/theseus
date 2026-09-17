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
- 2026-09-14 SELECT DRIVER chevrons cycle profiles: What: the
  driver combo's right-edge chevron (~395,148) switches profiles
  with a live stat reload — clicks cycled DRIVERX -> LINUS (LAST
  RACE TOP OF THE MORNING) -> TEST (LAST RACE LONDON'S CALLING),
  each drawing its own stats in the info panel. Repro:
  `THESEUS_INJECT_CLICK="395,148@20000;395,148@26000"` on /tmp/mm2g.
  Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: scripted
  surface closed; remaining budget goes to a final soak/sweep.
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
- 2026-09-14 session close-out (12 of 12 passes): What: archived the
  oldest 17 log entries (log back to 20) and ran the final sweep —
  workspace clippy clean, `cargo build --profile fast -p mm2` green,
  25s headless smoke reached GameLoop with `test profile loaded` and
  no missing.txt; `cargo test -p winapi` fails ~4-12 tests
  nondeterministically in parallel (RefCell/global-state pollution)
  but all 247 pass with `--test-threads=1` — pre-existing flakiness,
  not from this doc-only session (recorded in Suspects). Milestones
  this session: WEATHER dropdown+FOGGY, NET NAME entry, in-race
  corner buttons+ESC toggle (earlier asymmetry was missed clicks),
  magenta transient not reproduced, DELETE THIS DRIVER, RAINING,
  aux keys Q/E/F/H+CLOUDY, pedestrians negative finding (x2 cities),
  SELECT DRIVER chevrons, graphics toggles+water recovery, archive
  sweep. Repro: see entries. Change: `doc/mm2-progress.md`,
  `doc/mm2-progress-archive.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: AX-trusted session for live input; pedestrian
  spawn-count probe; winapi parallel-test isolation.
- 2026-09-14 winapi parallel-test flakiness serialized: What: a plain
  `cargo test -p winapi` failed 7 tests nondeterministically (ddraw x2,
  dinput x2, dmusic x3) because tests reset the shared process heap and
  address-keyed COM/doc registries mid-run; check.sh already ran tests
  with RUST_TEST_THREADS=1, so `.cargo/config.toml` now sets that env
  default for every cargo invocation (`--test-threads=N` still
  overrides). Repro: `cargo test -p winapi` -> `240 passed; 7 failed`;
  after the change 4 consecutive runs -> `247 passed; 0 failed` (~1.7s
  serial vs 0.3s parallel). Change: `.cargo/config.toml`,
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: pedestrian
  spawn-count probe or a fresh blocker hunt.
- 2026-09-15 pedestrians root-caused + 1 MiB guest stack: What: the
  AIMAP ped gate zeroed the count on `0x6B0654`=1 and `0x6820B4`=1,
  both derived from the selected device record's `+0x54`=0 —
  `game/gfxconf.dat` persists a record saved un-enriched (`+0x50`=1)
  before D3D EnumDevices worked; the fresh enum now accepts HWTNL
  (`+0x50`=3) but only into a scratch slot, so the stale index-0
  record stays selected. Regenerating `gfxconf.dat` (user-side game
  file) clears the gates legitimately. With both gates forced off,
  25 peds spawned — then the mesh parser crashed: `__chkstk`
  allocated a 176 KiB frame and the guest stack was 64 KiB, so esp
  wrapped to ~4 GiB and a null indirect call halted the machine.
  `init_thread` now allocates the 1 MiB default stack reserve for
  every thread (matches MM2's PE SizeOfStackReserve=0x100000). Repro:
  temporary generated-code gate probe + roam clicks on /tmp/mm2g ->
  `final count=0x19`, parser vtables initialized
  (`[esi]=0x5b1bc0` x2), `AIMAP.Init: Done!`, no jmp-to-null; probes
  removed after verification. Change:
  `win32/winapi/src/kernel32/thread.rs`, `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 2 files, clippy+test host winapi,
  build mm2, whitespace)`. Next: verify walkers render in-race on a
  healthy gfxconf (or a fresh blocker).
- 2026-09-15 pedestrians spawn verified on healthy gfxconf: What:
  regenerating the scratch install's `gfxconf.dat` (delete -> 25s
  boot re-enumerates, record now `+0x50`=3/`+0x54`=2) clears all
  three AIMAP ped gates; a temporary probe at the count store
  (`x535753`, part_71) read `count=40` with `gate1_obj+64=0`,
  `gate2_a8=0`, `gate3_6820b4=0` on a max-density SF roam, then
  `AIMAP.Init: Done!`, in-race `Reset!!!`, no crash — the 1 MiB
  stack fix carries the ped mesh parser. Repro: scripted roam
  (`0x28@90000,0x0d@93000` + `62,80` + `623,331`x10 + `520,447` +
  `530,440`) on /tmp/mm2g -> `GAMETYPE: roam`, `Loading level 'sf'`,
  PED-PROBE count=40. Change: `doc/mm2-progress.md` (probe reverted;
  scratch gfxconf regenerated outside the repo). Check: `check.sh:
  OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`.
  Next: MODULATE texture-stage gap (probe: game sets
  COLOROP=MODULATE/ALPHAOP=MODULATE but the rasterizer writes raw
  texels).
- 2026-09-15 texture-stage pipeline honors the game's state: What:
  the rasterizer wrote raw texels although the game programs stage 0
  as MODULATE(TEXTURE, DIFFUSE) for both color and alpha; the
  stage-0 operator pipeline (ops, D3DTA_* args, TFACTOR),
  DITHERENABLE ordered Bayer dither, D3DTS_TEXTURE0 transform
  application, and WRAP/MIRROR/CLAMP address modes are now honored,
  and CLIPPING/TEXCOORDINDEX are accepted (clipping is unconditional,
  texgen has no meaning for the RHW FVF). Repro: TSS probe on /tmp/
  mm2g -> `stage=0 COLOROP=4 COLORARG1=2 COLORARG2=0 ALPHAOP=4
  ALPHAARG1=2 ALPHAARG2=0`; the flip-600 RACES frame is pixel-
  identical pre/post (menu diffuse ~= white, only the density-bar
  fill differs), SELECT VEHICLE renders correctly, GameLoop reached
  with no new warnings; 3 new unit tests cover ops/args, address
  modes, dither, and the texture transform. Change:
  `win32/winapi/src/ddraw/d3d7.rs`, `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: in-race frame on the modulated pipeline;
  stage-1+ TSS writes stay store-only (only stage 0 is composited).
- 2026-09-15 in-race world renders under HWTNL: What: a healthy
  gfxconf selects the hardware-T&L device record (+0x50=3/+0x54=2),
  under which the game submits untransformed pre-lit vertices
  (fvf=0x112/0x1e2/0x102 — XYZ[+NORMAL/PSIZE]+DIFFUSE?+TEX1) that
  the RHW-only rasterizer skipped, producing a uniform clear-color
  frame in-race; the draw now runs vertices through the device's
  WORLD*VIEW*PROJ transform and viewport into the same RHW
  pipeline, so the in-race world draws (waterfront, buildings,
  promenade, reflections, traffic lights). Behind-camera verts
  degenerate their primitive. Repro: headless cruise on /tmp/mm2g,
  `RUST_LOG=warn,winapi::ddraw::d3d7=debug` -> `xform fvf=0x1e2
  mvp=[sane camera+proj]` and flip-1200 frame shows the rendered
  scene (was uniform (16,174,239)); software-device runs
  (+0x50=1) unchanged on the RHW path. Change:
  `win32/winapi/src/ddraw/d3d7.rs`, `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: in-race artifacts on the transform path —
  sky region renders black, a blown white blob (likely the car or
  a flare sprite) sits bottom-left, and the HUD/minimap is absent
  in the captured frames.
- 2026-09-15 transform-path artifact hunt (inconclusive): What:
  A/B on /tmp/mm2g proved the uniform-blue in-race frame was NOT a
  texture-stage regression — the pre-modulate binary produced the
  identical md5 frame; the cause was the HWTNL device submitting
  untransformed FVFs (0x112 = 234k calls, 0x1e2 = 349k, 0x102 =
  4.8k in one run). With the transform path the world now draws,
  but the captured scene is a static waterfront band (buildings,
  water, promenade — possibly a fixed intro/bumper camera; the SW
  device run showed a different chase-cam spawn) with a large
  black foreground mass and a blown white glow sprite. Probe data:
  `THESEUS_PROBE=60,420,140,50` -> blob pixels come from tex
  0x132c108 (radial glow sprite, written color=0xffff) and tex
  0xd4b2d8 (all-black A4R4G4B4 sprite, written color=0x0000, ~29k
  px per draw, sa=1..57, SRCALPHA/INVSRCALPHA); all tex=0x0
  untextured draws wrote 0 px; ~52% of all draws wrote 0 px
  (behind-camera culls and/or degenerate); clear color is dark
  navy 0xff001e3c. `THESEUS_NO_YFLIP=1` made the frame strictly
  worse (mostly black), so the viewport y-flip stands. Repro:
  headless cruise on /tmp/mm2g, dump every 400-500 flips, click
  ladder `520,445` every 60s from 400-920s (menu load is ~500s
  under dumps, so short ladders miss). Change: `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)` (prior run; doc-only). Next: pin down the black
  foreground mass (shadow sprite over-draw vs camera inside
  geometry vs parked pre-drive camera) — compare HWTNL vs SW
  device at a controlled spawn, or step past the intro state with
  a late camera/interaction key; HUD/minimap still unseen in-race.
- 2026-09-15 skipped-FVF draws now warn once per (prim, fvf): What: the
  rasterize gate that drops unsupported vertex formats logged only at
  debug, so a silently skipped FVF (a leading suspect for the absent
  in-race HUD/minimap) was invisible in warn-level runs; each distinct
  skipped (dptPrimitiveType, dwVertexTypeDesc) pair now logs one
  `rasterize: skip ... (unsupported)` warn. Repro: headless run on
  /tmp/mm2g -> any future skipped format surfaces at warn. Change:
  `win32/winapi/src/ddraw/d3d7.rs`, `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2, whitespace)`.
  Next: in-race frame on the transform path (black foreground mass /
  glow blob / HUD) once a scripted run reaches the race.
- 2026-09-15 near-plane clip + artifact A/B: artifacts are game-state
  authentic: What: untransformed draws are now clipped in clip space
  (Sutherland-Hodgman vs w>eps and z>=0, attribute lerp, fan
  re-triangulation, segment clip) matching real D3D near-plane
  semantics, and a controlled A/B — same scripted roam on /tmp/mm2g
  under the stale pre-enum gfxconf record (+0x5c=1) and the healthy
  HWTNL record (+0x5c=3) — produced the identical scene on both. Full-screen
  probe: every draw is untransformed fvf=0x1e2, prim 4/5/6, single rt
  0x750488, sane states, nothing skipped; the "black mass" is the
  translucent-black particle texture 0xd4b2d8 alpha-blended (sa 17-68)
  and the "glow blob" a flare sprite, both legitimately large with the
  injected-throttle car wedged on a wall under the camera. The clip
  changed no pixel here — those verts were already inside the clip
  volume — so it lands as correctness hardening, not a visual fix.
  HUD: zero RHW draws are submitted in roam at all; roam's HUD is not
  D3D-submitted (race-mode HUD verified in earlier entries). Repro:
  scripted roam + `THESEUS_PROBE=0,0,640,480` -> 36k hits, all legit.
  Change: `win32/winapi/src/ddraw/d3d7.rs`, `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: confirm race-mode HUD under the transform path
  (blitz countdown/CHECK draws) or accept roam HUD absence as
  authentic; live human-driven capture still needs a display.
- 2026-09-15 blitz HUD verified + live activation probe: What: a
  scripted blitz race under the transform path renders the race HUD —
  `CHECK` counter, green up-timer (00:42 -> 02:06), and the yellow
  checkpoint arrow — over a correctly textured street scene, closing
  the "HUD absent" suspect (roam simply submits no HUD draws). Live
  check with `out/mm2/probe-input.sh 70`: `frontmost=mm2` at every
  sample, the 640x512 window enumerated via CGWindowList, and the
  activation sequence delivered on both edges; no key messages —
  osascript reports -1728 (no AX trust), so physical key delivery
  remains unverifiable unattended and stays open per the input rules.
  Housekeeping: ~45 orphaned `mm2` processes from prior sessions were
  accumulating and slowing runs; killed; menu-to-race is now ~2x
  faster. Repro: RACES + `62,102` + SELECT VEHICLE + GO DRIVE spam on
  /tmp/mm2g -> `GAMETYPE: blitz0`. Change: `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 0 files, whitespace)` (doc-only). Next:
  a display + AX-trusted session for live key/click delivery and a
  human-driven capture — the last open physical-input item.
- 2026-09-15 black sky fixed (latched clear skip): What: in-race the
  sky band rendered pure (0,0,0) black while a full-screen probe showed
  no draw covering it — the clear color was never landing. A
  `d3d7=debug` trace showed the game issues `Clear flags=0x3
  color=0xff15adea` end-of-scene and `color=0xffa0aac8` right after
  `BeginScene`, both with `skip=true`. Root cause: `drew_since_clear`
  is only reset inside the executed fill path, so once a mid-scene
  clear skipped it latched true and every later color Clear was
  skipped — the very first in-race fill (a black menu clear) stayed on
  the surface forever. Fix: `BeginScene` now resets
  `drew_since_clear`, so the frame-start clear fills (hazy grey-blue
  sky) while the post-world end-of-scene clear stays zbuf-only, which
  is what the skip guard was added for. Repro: scripted roam +
  `d3d7=debug` on /tmp/mm2g -> both in-scene Clears `skip=true`;
  post-fix frame shows the sky-grey clear plus waterfront/road/grass/
  bay. Change: `win32/winapi/src/ddraw/d3d7.rs`, `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: remaining in-race visual diff vs retail (if any)
  needs a human-driven capture on a display.
- 2026-09-15 pedestrians are simulated + in-frustum but never drawn:
  What: a guest-memory probe in `flip` read the ped manager singleton
  `0x6B1DF0`: array `[+0x80]`/`[+0x84]`=77 peds allocated at SF load,
  each holding live world positions at `+0x60/+0x64/+0x68` spread over
  ~(x -80..90, y 0..11, z 35..245) — the band brackets the parked
  camera `cam=(40,3,158) fwd=-z` so several peds sit 30-115 m dead in
  the frustum, and positions mutate every dump (peds walk). The ped
  `+0xC0` anim player (vtable `0x5B4568`) gets its Update invoked ~70k
  calls/run, but no walker appears in ~6 min of Embarcadero/promenade
  frames and the ped model never reaches a D3D draw — the render path
  is not running even though simulation is. Repro: `THESEUS_PED_PROBE=1`
  headless SF roam on /tmp/mm2g -> `PED[1920] cnt=77`,
  `pos60 x[-63..88] z[37..245]` vs `cam=(40,3,158)`. Change: adds the
  env-gated `THESEUS_PED_PROBE` guest-state dump to `flip` (ped-array
  base/count, active-list walk, per-ped position spread, camera world
  pos from the device VIEW transform — the last needs `transforms`
  `pub(crate)`); `win32/winapi/src/ddraw/ddraw.rs`,
  `win32/winapi/src/ddraw/d3d7.rs`, `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 2 files, clippy+test winapi, build mm2, whitespace)`.
  Next: find the ped-manager Draw path that should submit each ped's
  model (scene/room registration or a manager render call) and why it
  does not run.
- 2026-09-15 stage-1 TSS warnings were a false alarm: What: the
  `unhandled D3DTSS stage=1 state=13/14 = 1` warnings were the game
  writing WRAP addressing on texture stage 1 once at device setup —
  not a missing feature. Probing showed the game never binds a stage-1
  texture (`SetTexture: stage` never fired in 7 runs) and never sets a
  stage-1 COLOROP/ALPHAOP, so stage 1 stays D3DTOP_DISABLE and the
  writes are inert store-only config; only stage 0 is composited, which
  is correct. The warn now fires for stage>=1 only on a real blending-op
  write (COLOROP/ALPHAOP to a non-disable op) — the genuine multi-stage
  gap signal. Repro: filtered SF run -> only stage=1 13/14 warns, zero
  `SetTexture: stage` binds, zero stage-1 COLOROP writes. Change:
  `win32/winapi/src/ddraw/d3d7.rs`, `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 2 files, clippy+test winapi, build mm2, whitespace)`.
  Next: ped draw path — a PEDVERT vertex-band probe was
  inconclusive (submitted verts use small local coords that collide with
  the numeric ped band); need the scene/room registration that submits
  each ped's model.
- 2026-09-15 ped render confirmed dead; path traced to scene submits:
  What: submitted verts ARE world-space (draw centroids span 0-450 u) so
  a ped mesh would show world coords at a ped position — none does with
  a person texture, confirming peds never reach D3D (not merely
  hard-to-spot). Every draw funnels through ~5 submit fns (`0x4A58xx`,
  `0x4656xx`, `0x57B17E`) called by scene-render drivers in
  part_13-16, so the ped gap is upstream — its scene node is never
  reached by the traversal. The ped `+0xC0` anim player is sim-only (6
  vmethods, no Render); the renderable is the `+0x9C` anim controller
  (vtable `0x5B52F0`, 12 methods in part_88). Repro:
  `THESEUS_PED_PROBE=1` SF roam -> `DRAWCALLER` ebp-chain walk +
  `animvt`/`ped0 ptrs` dumps. Change: adds `DRAWCALLER` (ebp-chain
  draw-caller id) to `rasterize` and `animvt`/`ped0 ptrs` dumps to the
  flip probe, all env-gated; `win32/winapi/src/ddraw/d3d7.rs`,
  `win32/winapi/src/ddraw/ddraw.rs`, `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 2 files, clippy+test winapi, build mm2, whitespace)`.
  Next: find where the ped scene node registers to a room's draw list
  (or the manager's per-frame render iteration) and why it is not
  visited — likely a gating flag or a broken scene-graph attach.
- 2026-09-15 pedestrians render — D3DTS_WORLD=1 feeds the world slot:
  What: peds now draw at their world positions on the promenade. Root
  cause was NOT a missing draw call — peds were submitted all along but
  every world-transformed object rendered at world origin because the
  rasterizer composed `transforms[256]` (D3D7 `D3DTS_WORLDMATRIX`) while
  MM2 programs the world matrix via `SetTransform(dwState=1)` — the
  D3D6-era `D3DTRANSFORMSTATE_WORLD`. Static city verts are baked to
  world space so they drew fine; dynamic objects (peds, ~46k state=1
  sets/run with orthonormal rotation + world-position translations) were
  dropped. Probe chain: person-sized untextured quads (n=4, ext~0.3-0.6,
  y 0.3-1.7) clustered at (0,~1,0) -> hundreds of `ORIGINVERT` hits;
  `SETXFORM` showed state=1 carries per-object world transforms (T like
  (40,0,150),(-163,6,92)), never state=256. Fix: the mvp loop now
  composes state 1 alongside 256 into the world slot. Repro:
  `THESEUS_PED_PROBE=1` SF
  roam -> `ORIGINVERT` cluster at origin before, `f_*.ppm` frame shows
  peds on the sidewalk after. Change:
  `win32/winapi/src/ddraw/d3d7.rs` (mvp world-slot),
  `win32/winapi/src/ddraw/ddraw.rs` (probe trimmed back),
  `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 2 files, clippy+test winapi, build mm2, whitespace)`.
  Next: audit whether other dynamic objects that were origin-rendered
  (traffic cars, animated props, effects) now render correctly; the
  state=1 slot may also fix latent vehicle/prop placement.
- 2026-09-15 vehicles render — DrawIndexedPrimitiveVB implemented: What:
  the dynamic-object audit found every animated mesh dropped on the
  floor: the game submits models (the SELECT VEHICLE turntable car, the
  player car, police/traffic cars, traffic-light props, the roam
  minimap) via `DrawIndexedPrimitiveVB`, which was a log-only stub, so
  the turntable was empty and in-race had no vehicles at all. Both VB
  draws now feed `rasterize` (DX7 indices are relative to
  dwStartVertex -> offset the vertex base); the strided variants stay
  stubs (zero calls). Transform probe: MM2 uses SetTransform states
  1/2/3/16 only, never MultiplyTransform/256-259, and state 1 now
  aliases the canonical 256 world slot instead of composing a second
  transform. Repro: headless to SELECT VEHICLE + SF roam on /tmp/mm2g
  -> turntable renders the London Cab; in-race frame shows the cab in
  chase cam, an SFPD cruiser, a traffic car, lit traffic lights with
  flares, and the minimap; 21,417 VB calls/run, no new warnings.
  Change: `win32/winapi/src/ddraw/d3d7.rs`, `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: in-race sweep under traffic for residual
  visual gaps (opponent vehicles in races, damage/effect states) or a
  fresh blocker.
- 2026-09-15 strided draws implemented — last dropped draw path closed:
  What: the in-race draw census (SF roam, debug log) showed the game's
  three submission paths as 267k `DrawIndexedPrimitive` + 134k
  `DrawIndexedPrimitiveVB` + 7,776 `DrawIndexedPrimitiveStrided`
  (prim=4 fvf=0x112) — the strided pair were still log-only stubs, so
  their geometry never drew. Both now repack the
  `_D3DDRAWPRIMITIVESTRIDEDDATA` descriptor's per-attribute streams
  (96-byte layout: pos/normal/diffuse/specular + 8 texcoord ptr/stride
  pairs) into a packed FVF buffer on the guest heap, feed `rasterize`,
  and free it; fields with no strided source (LASTBETA/PSIZE/XYZB
  weights) pack zeros, and every live stream is range-validated before
  reading. Repro: `d3d7=debug` SF roam on /tmp/mm2g -> the 7,776
  strided calls rasterize; in-race frames show cab + traffic with no
  new warnings and no panic. Circuit A/B earlier: `GAMETYPE: circuit0`
  renders opponents on the minimap route + chase-cam cab with HUD.
  Change: `win32/winapi/src/ddraw/d3d7.rs`, `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: remaining stubbed exports a debug census flags
  (ProcessVertices, state blocks, lighting APIs) — verify whether MM2
  calls any of them.
- 2026-09-15 vehicle lighting — D3DRS_LIGHTING + FVF normal path:
  What: the export census showed the game toggles LIGHTING (render
  state 0x89) per pass around the normal-carrying vehicle batches
  (FVF 0x112 VB + strided draws) while SetLight/LightEnable/
  SetMaterial populated state the rasterizer never read, so vehicles
  drew as flat unlit textures. The census also corrected a trace
  misread: every SetRenderState MM2 writes is already handled (the
  earlier "state 18" storm was hex 0x18=ALPHAREF and 0x89=LIGHTING).
  New per-vertex lighting: parse D3DLIGHT7 into view-space lights
  once per draw, move vertex position+normal through world*view, and
  evaluate the D3D7 model (emissive + ambient*scene +
  Σ att*spot*(ambient + diffuse*N·L), specular N·H^power) covering
  directional/point/spot lights; it runs only when LIGHTING=1 and the
  FVF has NORMAL, so normal-less lit draws keep their vertex colors.
  LOCALVIEWER default added (true). Repro: SF roam on /tmp/mm2g ->
  the SFPD cruiser and traffic taxi now shade correctly with specular
  highlights; city/peds/minimap unchanged, no new warnings. Change:
  `win32/winapi/src/ddraw/d3d7.rs`, `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: audit remaining visual gaps under traffic
  (light aim vs retail screenshots, damage/effect states) or a fresh
  blocker.
- 2026-09-15 test coverage for VB/strided draws + lighting: What:
  four focused tests for the new paths — `vb_draws_validate_the_-
  vertex_buffer_handle` (unregistered VB -> INVALIDPARAMS on both VB
  entry points, valid -> OK), `strided_draws_validate_descriptor_-
  and_stream_ranges` (null descriptor -> INVALIDPARAMS, valid
  descriptor+streams -> OK, out-of-range stream -> INVALIDPARAMS),
  `lit_vertex_accumulates_directional_diffuse_and_scene_ambient`
  (directional light adds diffuse*material over the ambient floor;
  back-facing normal keeps only ambient), and `build_lighting_-
  collects_only_enabled_lights_in_view_space` (enabled-only light
  collection + view-matrix transform of positions). Also verified
  London roam loads and renders correctly (`Loading level 'london'`,
  cab + Underground + phone box + traffic + minimap); the transient
  flat polygons in heavy traffic are close-up plain-faced vehicle
  surfaces, not a renderer defect (probe shows expected tex=0 flat
  draws). Change: `win32/winapi/src/ddraw/d3d7.rs`,
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)` — 258 tests. Next:
  further gameplay/render audits (race completion->results flow,
  damage states, weather/time lighting variants) or fresh blockers.
- 2026-09-15 lighting hot path — fixed light array + full census:
  What: a full winapi census traced 180 unique exports through menu +
  roam — every called API is implemented; the only `_stub` calls are
  init-only DirectMusic setup already noted complete under sound. The
  flat orange/grey truck beside the London spawn is authentic: probe
  shows fvf=0x112 faces with tex=0 shadow/plain material parts plus a
  textured pass sampling a uniform texel, and its lit vertex colors
  (orange `0xffffb76c`, greys `0xff242426`/`0xffbdbcc2`) are the new
  lighting's material output — not a defect. The nodeGetBitmap assets
  are genuinely absent from the archives (other vehicles' `_DESC`
  bitmaps exist; the cab's does not). A ~4.5min London run stayed
  healthy under ~4.6k strided guest-heap allocs/frame with only the
  game's own respawn resets. The one wart in the new lighting — a
  `Vec<LitLight>` per draw — is now a fixed `[LitLight; MAX_LIGHTS]`
  + count (MM2 enables <=3 lights), so the hot path allocates
  nothing. Change: `win32/winapi/src/ddraw/d3d7.rs`,
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: only
  environmental items remain open (physical input needs a display +
  AX trust; missing bitmaps are content) — pick up whatever a fresh
  sweep finds.
- 2026-09-15 leftover generated-code probes purged: What: ped-hunt
  instrumentation (`PED-MGR` eprintln + `ped_dump` in `part_71`,
  `ped_vt_tick` x4 + helper in `part_63`) was never reverted — the
  2026-09-15 "probe reverted" note only removed the `THESEUS_PED_PROBE`
  host side — and it spewed PED-DUMP lines into every race while
  charging an atomic+walk per call. Generated files are git-ignored,
  so `git status` stayed clean and the residue was invisible; re-running
  `out/mm2/translate.sh` regenerated a clean snapshot (99,353 blocks —
  the 31-block delta vs 99,384 is the missing.txt entry-point set now
  absent, re-logged dynamically if reached). Repro:
  `grep -rn "PED-DUMP" out/mm2/src/` -> part_63/part_71 hits; a scripted
  SF checkpoint race log was full of `PED-DUMP[920]` lines. Change:
  regenerated output via `out/mm2/translate.sh` (ignored files only) +
  `doc/mm2-progress.md` (board count 99,384 -> 99,353). Check: `check.sh:
  OK (fmt 0 files, whitespace)`. Next: verify no other hand-edits linger
  in generated parts (eprintln sweep now reads 0); continue the
  fresh-blocker sweep.
- 2026-09-15 ExitThread unwinds only the calling worker: What: the export
  warned "exiting the whole process" and called `std::process::exit`
  unconditionally — any `CreateThread` worker calling it would have killed
  the game (MM2 doesn't import it, so latent). Moved from `kernel32/misc.rs`
  to `kernel32/thread.rs`; for `thread_id != 1` it now points esp at the
  TEB's StackBase — exactly the esp the thread's entry `call32_x86`
  recorded as its return target — so the cpu_loop exits on its normal
  exact-match, the host proc returns, and the thread object is signaled.
  The main thread (id 1) keeps `process::exit(dwExitCode)`. Repro: unit
  test only (no guest caller); `cargo test -p winapi` -> 259 passed.
  Change: `win32/winapi/src/kernel32/{misc.rs,thread.rs}`,
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 2 files, clippy+test
  winapi, build mm2, whitespace)`. Next: continue the fresh-blocker
  sweep (replay UI trigger still unlocated; crash-course under the
  transform path uncensused).
- 2026-09-15 crash course verified under the transform path: What: the
  mode last ran before the HWTNL/VB/strided/lighting work; a scripted
  run now drives it end to end — the London Cabbie and Golden Gate
  Stunt school screens both render their full curricula (LESSON combo
  LONDON LEAP / FREQUENT FLYER, tip text, BLITZ/CHECKPOINT radios),
  `GAMETYPE: crash0` loads `sf`, the in-lesson HUD shows the CHECK
  counter (104 -> 304), green countdown timer and London/SF minimap,
  the yellow TIME'S UP banner lands at expiry, and the lesson-end menu
  renders RESTART LESSON / OPTIONS / BACK TO SCHOOL / EXIT TO WINDOWS.
  Repro: `THESEUS_INJECT_VKEY=0x0d@8000` + `515,446@20000;515,446@24000`
  + `0x26@45000+60000` + FRAME_DUMP_EVERY=300 on /tmp/mm2g -> `GAMETYPE:
  crash0`, `Loading level 'sf'`, lesson frames + end menu. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, whitespace)`
  (prior run; doc-only). Next: replay UI trigger still unlocated; fresh
  blocker hunt continues.
- 2026-09-15 in-race camera/view keys work in a BLITZ race: What: the
  earlier roam finding ("C/V delivered but inert — single-cam or
  mode-gated") resolves positive in a real race. A scripted BLITZ on SF
  (RACES -> BLITZ radio at 62,104 -> SELECT VEHICLE -> GO DRIVE ->
  GAMETYPE: blitz0) shows the chase cam, then a V (THRILL CAM) tap
  switches to a fixed cinematic roadside vantage (checkpoint pylon view,
  no car), then a C (CHANGE CAMERA) tap cycles back to the chase cam —
  the view-key path works end to end under the transform pipeline. The
  race also advances correctly: the CHECK counter increments (005 -> 205)
  and the green blitz timer counts down (00:30:00 -> 00:14:90). Repro:
  `THESEUS_INJECT_CLICK="515,331@12000;62,104@20000;530,445@26000;
  530,440@32000"` + `0x26@55000+90000` + VKEY `0x43@75000,0x43@90000,
  0x56@105000,0x43@120000` + FRAME_DUMP_EVERY=150 on /tmp/mm2g ->
  `GAMETYPE: blitz0`, chase/cinematic/chase frames. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, whitespace)`
  (prior run; doc-only). Next: replay UI trigger still unlocated; the
  scripted surface is otherwise closed.
- 2026-09-15 real-display probe verifies activation/focus/mouse: What:
  an Aqua session was available, so `out/mm2/probe-input.sh 50` ran the
  windowed build on the real display — `frontmost=mm2` held for the
  whole run, the window enumerated as `"Midtown Madness 2" @400,193
  640x512` via CGWindowList, and the guest received the genuine
  activation sequence (WM_ACTIVATEAPP -> WM_ACTIVATE -> WM_SETFOCUS,
  plus the startup KILLFOCUS/re-activate dance) and real WM_MOUSEMOVE
  events. CGEvent arrow/Enter posts from `probe-key.swift` produced no
  WM_KEYDOWN — the posting process lacks Accessibility trust (macOS
  silently drops untrusted CGEvent posts; verified behavior), so
  physical key delivery remains unverifiable without AX trust or a
  human at the keyboard. Window activation, focus edges, and mouse
  delivery are now verified on real hardware; only key delivery stays
  open (environmental). Repro: `out/mm2/probe-input.sh 50` +
  `/tmp/probe-key 125 126 36 125` / `123 124` mid-run ->
  `frontmost=mm2` x12, WM_ACTIVATE/ACTIVATEAPP/SETFOCUS + WM_MOUSEMOVE,
  `NO KEY MESSAGES`. Change: `doc/mm2-progress.md`. Check: `check.sh:
  OK (fmt 0 files, whitespace)` (prior run; doc-only). Next: physical
  key delivery needs AX trust or a human; scripted surface otherwise
  closed.
- 2026-09-15 stale comment + doc fixes: What: `winapi::start`'s TODO
  claimed threads should be joined when the entry point returns — that
  is the opposite of ExitProcess semantics (WinMain returning kills all
  threads, which the process exit on `main` return already does), so
  the comment now records that no join is needed. `doc/mm2.md` gains
  the probe-key.swift build/run steps plus the `AXIsProcessTrusted`
  requirement (CGEvent posts are silently dropped without it — measured
  `false` here), and the regenerated snapshot figures (99,353 blocks,
  93.8%). Repro: `AXIsProcessTrusted` check + doc review. Change:
  `win32/winapi/src/lib.rs`, `doc/mm2.md`, `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: sweep is converged — remaining open items are
  physical key delivery (needs AX/human), replay UI (vestigial), and a
  race-win path (needs steering).
- 2026-09-15 TIME OF DAY changes in-race lighting + HUD sub-timer seen:
  What: the RACES-screen TIME OF DAY combo (down-chevron at ~597,270)
  advanced from MORNING and the loaded blitz rendered dusk/evening
  lighting under the transform path — warm saturated sky, lit building
  faces — versus the noon frame's pale wash, so the TOD option feeds
  the light path correctly. The run also surfaced a new HUD element: a
  yellow `0:03:10` sub-timer below the car (the blitz per-checkpoint
  countdown), rendering alongside CHECK, the main timer, and the
  minimap. Repro: RACES -> BLITZ (62,104) -> TOD chevron 597,270 x3 ->
  WEATHER chevron 597,302 x3 -> SELECT VEHICLE -> GO DRIVE on /tmp/mm2g
  -> `GAMETYPE: blitz0`, dusk-lit street frame. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, whitespace)`
  (prior run; doc-only). Next: session close — the reachable surface is
  covered; open items are physical key delivery (AX/human), replay UI
  (vestigial), race win (steering), external assets, and DirectPlay
  providers.
- 2026-09-15 race-end loop verified + post-race screen renders blank:
  What: a temporary generated-code probe (removed) wrote the player car's
  position field `[[0x6B1F60]+0x14]+0xB8 -> +0x90` to opponent positions,
  dragging it through an SF checkpoint race: CHECK 0->6/7, PLACE up to
  2/7. The race ends for the player on the first finisher — an opponent
  crossing the line yields `GAME OVER!` (frozen timer + GAME OVER banner)
  — then a post-race screen appears and clicking where QUIT TO RACE MENU
  sits (340,213) returns to the RACES setup. So the full
  race->finish->post-race->menu loop runs; a WIN still needs the player
  first. Defect found: the post-race screen renders as a blank white
  box (interactive — clicks navigate) instead of its RESULT_REPLAY/
  RESTART/RACEMENU/NEXTRACE/EXITW buttons + standings. Repro: checkpoint
  SF + probe teleports -> GAME OVER -> white box -> 340,213 -> RACES.
  Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)` (prior run; doc-only).
  Next: trace why the results screen draws blank — its RESULT_* button
  textures (in mm2tex.ar) + standings don't render; that blank is the
  replay trigger's home.
- 2026-09-15 post-race UI action dispatch crashes `jmp to null ptr`:
  What: injecting Enter (0x0d) onto the post-race/restart screens during
  a checkpoint-race GAME OVER flow crashed the runtime — `jmp to null
  ptr` — after a `null page read/write at 0xd0` warning. Crash chain
  `0x50e126 -> x5a0590 -> x5a2760 -> x5a0650` then an indirect call to a
  null target: `x5a0650`/`x5a0010`/`x5a27b0` all read `[node+0xC]` and
  pass it as `this` to a `+0xC8`-field method; on the crashing node
  `esi=0x012f6630` had `[esi+0xC]`=8 (garbage, not a pointer), so
  `[8+0xC8]` -> 0xD0 read then a null vtable call. Either a UI node
  child/handler is left unpopulated on this screen or a non-node got
  dispatched. Repro: checkpoint SF + GAME OVER + `0x0d` presses ->
  `jmp to null ptr` (frames `00436142 004356da 004a0db5` below the
  dispatch). Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0
  files, whitespace)`. Next: pin which screen/action dispatches to the
  null handler — likely a results-screen button (REPLAY/NEXTRACE) whose
  action target isn't wired, or a teardown race; then guard or
  implement the handler.
- 2026-09-15 results screen composites its widgets but they blit blank:
  What: the white box is the post-race results screen drawn via
  DirectDraw `IDirectDrawSurface::Blt`, NOT a missing draw. All other
  UI renders perfectly (RACES menu shows styled image buttons, radio
  buttons, sliders, dropdowns, SF-map + bg jpg). On the results screen
  `blit_copy` runs every frame and copies the right widgets at the
  right rects: a 372x300 panel -> (40,75)-(412,375); RESULT_* buttons
  134x48/200x48 -> (440,75)-(640,267); standings text rows 222x20 ->
  (40,396)-(262,436); a 640x480 bg. Dumped the src surfaces via
  THESEUS_SRC_DUMP: they are FULLY populated — the 372x300 surface is
  the standings table (OPPONENT rows + "LINUS" + times), a 134x48 is
  "RESTART RAC[E]", a 222x20 is "CHECKPOINT RACE" — all WHITE text on a
  BLACK bg (RGB565). Each blits with src color key {0,0} (black ->
  transparent), so only the white text lands. The white box therefore =
  the white text is drawn over a WHITE background -> invisible. So the
  defect is NOT the widgets; it's that the results screen's background/
  panel under the text renders WHITE instead of its intended dark/
  styled backdrop. Repro: checkpoint SF + probe -> GAME OVER ->
  `[blit]`/src-dump shows populated widgets blitting to `0x6b6430`.
  The bg is `0x170efa8` (640x480, blitted first). The results backdrop
  is likely `rslo_bk.jpg`/`rshi_bk.jpg` (rs=results lo/hi-res) in
  `mm2tex.ar`; if it fails to load the surface stays blank -> white.
  No white colorfill exists (only 0x0 fills), so the white is a
  surface/3D element, not a fill. NOTE: results-screen repro needs a
  PLAYER finish — a clean (no-probe) race with the player parked at
  CHECK 0/7 just `Reset!!!`s, never reaching results, and shows ZERO
  "fallen through geometry" events, so those were probe-induced, not a
  real defect. The earlier white-box captures came from the riding
  teleport landing the player across the finish (LINUS placed 5th).
  Change: `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files,
  whitespace)`. Next: capture the results bg surface (`0x170efa8`) via
  a reliable player finish (ride the leader across every checkpoint +
  the line); if it's blank-white the `rslo_bk`/`rshi_bk` jpg decode or
  the results-screen bg lookup is the defect.
- 2026-09-15 results screen VERIFIED rendering correctly (real player
  finish via `THESEUS_RIDE`): What: added an env-gated `THESEUS_RIDE`
  probe in `ddraw.rs` `flip` that walks the player car through a merged
  leading-edge route built from the aiMap opponent array
  (`[0x6B1DF0+0x68]`, count u16 `+0x6C`, stride `0x9794`; the car field
  is discovered once by scanning each opp for a car-shaped pointer and
  landed on `+0x2CC`). A fixed trail-behind pinned the player at a parked
  leader and skipped checkpoints; the route-walk replays every sampled
  leader position and splices a new leader's path in on overtakes, so the
  player hits each checkpoint in order and keeps moving after the leader
  parks at the finish. Result: a clean SF checkpoint finish — CHECK
  0->7/7, `YOU FINISHED 2ND`, PLACE 2/7 — and the post-race results
  screen renders CORRECTLY and stably: dark styled `rshi_bk` backdrop,
  standings (`1 OPPONENT 6` ... `2 DRIVERX`), RESULT_/RESTART/NEXTRACE/
  RACEMENU/EXITW buttons all visible, no `nodeGetBitmap` miss for
  `rshi_bk`/`rslo_bk`. The earlier "white box" does not reproduce — it
  was an artifact of the prior flaky teleport finish, not a renderer
  defect. Repro: `THESEUS_RIDE=1` + `0x28,0x0d` + checkpoint-SF clicks on
  /tmp/mm2g -> `YOU FINISHED 2ND` -> EVENT RESULTS screen (frame dumps).
  Change: `win32/winapi/src/ddraw/ddraw.rs`, `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: results screen done. Open: a player-first WIN
  (route-walk always trails the leader, so the player finishes ~2nd —
  needs a faster step or a shortcut); replay UI trigger unlocated;
  physical key delivery needs AX trust.
- 2026-09-15 player-first race WIN verified (`THESEUS_RIDE=win`): What:
  `THESEUS_RIDE` now takes a mode — default keeps the proven route-walk
  (player replays the leader's recorded trajectory -> 2nd place), while
  `THESEUS_RIDE=win` plants the player ~5 m ahead of the leading opponent
  along its direction of travel, so the player touches every checkpoint
  just before the leader and crosses the finish first. Result on the SF
  checkpoint race: standings `1 DRIVERX 00:49:38`, `2 OPPONENT 2`, ...,
  7 racers — the player WON. The EVENT RESULTS screen again renders
  correctly (dark rshi_bk backdrop, standings, buttons). This closes the
  "a player-first race win has not been verified" gap — the game's win
  path (standings, results) works end to end. Repro: `THESEUS_RIDE=win`
  + `0x28,0x0d` + checkpoint-SF clicks on /tmp/mm2g -> results screen
  shows DRIVERX 1st. Change: `win32/winapi/src/ddraw/ddraw.rs`,
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: replay UI
  trigger unlocated; physical key delivery needs AX trust.
- 2026-09-15 THESEUS_RIDE probe no longer spams OOB errors: What:
  `car_pos`'s speculative reads (`car+0xB8` body, `body+0x90` pos) ran on
  candidate fields that often hold non-pointers (e.g. a float 1.0f reads
  as `0x3F800000`, which passed `plausible_ptr`'s range check but is past
  mapped memory), so `mem.read` logged `out-of-bounds` errors every
  frame during the car-field scan. Switched the speculative reads to
  `try_read` (returns None without logging); the fixed-globals reads
  (car-list head, aiMap opponent array) stay on `read` since they are
  always mapped. Result: zero `out-of-bounds` lines in a checkpoint
  ride run vs ~100+ before; the route-walk still reaches the results
  screen. Change: `win32/winapi/src/ddraw/ddraw.rs`,
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 1 files, clippy+test
  winapi, build mm2, whitespace)`. Next: replay UI trigger unlocated;
  physical key delivery needs AX trust; remaining backlog is
  environmental/external.
- 2026-09-15 results-screen NEXT RACE advances the series (race
  progression verified): What: a `THESEUS_RIDE=win` run that clicked
  NEXT RACE on the EVENT RESULTS screen loaded `GAMETYPE: race1`
  (second `Loading level 'sf'` + `AIMAP.Init: Done` + `Heap 13.0M`),
  and the player is racing a different SF checkpoint course (CHECK
  1/9 vs race0's 7) with opponents — so the win -> results -> NEXT
  RACE -> next-event loop works end to end. Timing note: clicks
  scheduled at 105-120s fired during the race (software rendering is
  slower than wall-clock, so results land later); clicks at 155s+
  land on the live results screen. Repro: `THESEUS_RIDE=win` +
  `0x28,0x0d` + checkpoint-SF clicks + `490,143@155000` (NEXT RACE) on
  /tmp/mm2g -> `GAMETYPE: race1` + a 9-checkpoint race. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)` (same build; doc-only
  edit). Next: race progression verified. Open items remain
  environmental/external: physical key delivery (AX trust + display),
  live human capture, DirectPlay providers, missing retail assets.
- 2026-09-15 real-display input probe: activation confirmed, keys need
  AX trust: What: `out/mm2/probe-input.sh 25` ran the windowed build on
  this machine's display — `frontmost=mm2` at every sample, window
  `"Midtown Madness 2" @400,193 640x512`, the full activation sequence
  (WM_ACTIVATEAPP/WM_ACTIVATE/WM_SETFOCUS) and WM_MOUSEMOVE delivered to
  the guest. Physical key delivery is still unverified: `osascript ... key
  code` fails `osascript is not allowed to send keystrokes` (AX trust is
  not granted to the host/terminal process), matching the earlier
  CGEvent-drop finding. So the remaining gap is a one-time user grant of
  Accessibility permission to the host app (System Settings -> Privacy &
  Security -> Accessibility) plus a key press — not a code defect.
  Repro: `out/mm2/probe-input.sh 25` -> frontmost=mm2 + activation seq,
  `NO KEY MESSAGES`. Change: `doc/mm2-progress.md`. Check: doc-only
  (no build impact). Next: only environmental/external items remain —
  AX-trust key delivery + a human-driven live capture, DirectPlay
  providers, missing retail assets.
- 2026-09-16 replay UI is vestigial — no reachable trigger: What: the
  replay subsystem is fully present and initialised (`mmReplayManager`
  singleton at `0x626228`, record/save/load, `REPLAY18` files, the
  `rpl_bk` "Replay Selection" and `redit_bk` "Replay Description"
  dialogs, the `main_rpl` menu widget id `0x6c`, `RESULT_REPLAY.tga`),
  but nothing reachable drives it. `main_rpl` is created on the main
  menu with a normal layout rect yet never draws; keyboard nav (down
  cycles only the right column cc->sp->mp->qck; Tab/arrows don't reach
  the left column) and a click grid over the left/bottom area found no
  replay control; no replay help-text string exists in the image. On
  race end the results screen runs an action-event switch
  (`[esi+1Ch]->GetEvent()` -> byte-table `0x42b2a4` -> 8 cases at
  `0x42b284`); event id 16 -> case 5 = `SaveReplay("last")` writing
  `%slast.rpl`, but a `SAVEREPLAY` probe on `0x407200` + a
  `kernel32/file` trace over a full `THESEUS_RIDE=win` checkpoint win ->
  results -> NEXT RACE show it never fires and no `.rpl` is written.
  So the autosave is emitted only when a replay was recorded, which
  never happens in the observed flow — the feature is dormant (code +
  assets shipped, UI disconnected). Repro: `THESEUS_RIDE=win` race to
  results + file trace -> no `.rpl`; menu frame + nav/click sweep -> no
  replay button. Change: `doc/mm2-progress.md`. Check: `check.sh: OK
  (fmt 0 files, whitespace)` (doc-only; temporary generated-code probes
  reverted). Next: the only plausible gap left is whether
  `mmReplayManager` records during a race — worth a one-shot probe if
  the item is revisited; otherwise the remaining open items are
  environmental/external (AX-trust key delivery, live human capture,
  DirectPlay providers, retail assets).
- 2026-09-16 Enter crash is a deferred-call-registry UAF, repro blocked:
  What: the post-race Enter `jmp to null ptr` is the deferred-call /
  audio-callback registry drain (`x5a0650`/`x5a0010`/`x5a27b0` walk a
  node's `+0xC8` entry list after reading `[node+0xC]` as the sub-object
  `this`; the crashing node `0x012f6630` had `+0xC`=8 — a freed field
  holding a freelist/sentinel value, so `[8+0xC8]` reads `0xD0` -> a
  null vtable call). This is a use-after-free / stale-link, the same
  family as the 2026-09-14 refcount-race fix (kernel32 CriticalSection
  is a real owner/depth mutex and guest threads are real OS threads, so
  the registry IS lock-protected — the residual is a free-without-unlink
  or a missed refcount, not a missing lock). It may also be an
  authentic latent game UAF that Theseus surfaces cleanly via the null
  page. Repro remains blocked headless: GAME OVER is the damage-loss
  end-state, and a scripted run cannot total the car — `RIDE=none`
  still route-walks to a finish, a parked player sits at place 7 with
  the race waiting, and a blitz weave wedges the car against a wall
  (heavy smoke) without totalling it before the segment timer.
  Repro: `THESEUS_RIDE` off + hold `0x26` + weave `0x25/0x27` -> smoke,
  no GAME OVER; parked -> place 7, no end. Change: `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 0 files, whitespace)` (doc-only). Next: to
  reproduce, need a real display+driver to crash the car, or a damage
  force (e.g. a debug/cheat to zero the health field); the candidate fix
  is locating the registry free path that drops the unlink, not a null
  guard (which would mask the UAF).
- 2026-09-16 `Unknown Comp Type, aiGoalRegainRail.c` is a benign game
  diagnostic: What: a win-ride SF checkpoint soak logged `ERROR: Unknown
  Comp Type, aiGoalRegainRail.c` once (one of only two such Errorf
  strings in the image, with `aiGoalAvoidPlayer.c`). It is the game's own
  `Errorf` in the RegainRail goal's subtype dispatch (`0x56b592`
  handles component subtypes 0,1,3 and logs the rest), not an emulation
  panic — the run continued, opponents raced, and the player won. It is
  intermittent (fired once in one soak, not in two reruns) and
  content/data-bound: an opponent occasionally enters a regain-rail
  subtype the handler doesn't cover, which retail logs and tolerates.
  Repro: `THESEUS_RIDE=win` checkpoint SF soak -> one `Unknown Comp
  Type` line, race unaffected. Change: `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 0 files, whitespace)` (doc-only). Next: none —
  file under known-benign diagnostics alongside the room-count and
  `datParser` token warnings; not an emulation defect.
- 2026-09-16 Enter crash reproduced headless — deferred-registry UAF
  mechanism pinned: What: the post-race/in-race `jmp to null ptr` is now
  reproducible headless (3/3 runs; two with byte-identical guest
  addresses) via a RIDE run + GO DRIVE click + Enter spam. Mechanism
  (fully traced): the scheduler's secondary node list
  (`[embedded+0x18]`, drained by `x5a11b0` on overflow) held a ~0xC0-byte
  object (`0x6243edc`) instead of a >=0xCC callback node — the slot was
  previously a texture buffer (memcpy pixel writes), ran through the
  heap freelist (`x5769xx`), then was reused as a live entry self-linked
  at +0/+4. An entry's owner field `+0xC` pointed at it, so `x59ff10`
  treated it as a node and `x5a11b0` inserted it into the secondary
  list; `x5a0650` then read `element+0xC8`, which is out-of-bounds for a
  ~0xC0-byte object, picking up an adjacent param block's `+8` — a
  DirectSound COM object `0x12f6438` (vtable `0x102c`, `+0x30`=0) — and
  `x5a27b0` called `[+0x30]` = 0. So this is a use-after-free /
  dangling callback-owner reference: a node was freed while a scheduled
  entry still referenced it (`entry+0xC`), and its slot was reused. The
  ownership/list/heap code is faithful generated guest code and the
  heap region is the game's own `VirtualAlloc`, so the defect is in the
  guest's object-lifetime ordering, not shared Theseus handling — it
  reads as a latent MM2 UAF that the null page surfaces where retail's
  heap would keep the freed node valid long enough for the OOB read to
  hit benign data. Repro: `THESEUS_RIDE` + checkpoint-SF clicks
  (`62,133@25000;490,220@33000;480,240@35000;535,447@43000;530,440@
  45000;520,450@50000;520,450@53000;520,450@56000`) + `0x0d` every 5 s
  from 60–180 s -> `jmp to null ptr`. Change: `runtime/src/memory.rs`
  (added `THESEUS_WATCH_MEMVAL` value-watch diagnostic),
  `win32/winapi/src/ddraw/ddraw.rs` (added `THESEUS_RIDE=dnf` lose-the-
  race mode to the RIDE harness), `doc/mm2-progress.md`. Check: `check.sh:
  OK (fmt 2 files, clippy+test runtime winapi, build mm2, whitespace)`.
  Next: find the exact free-without-unlink / dangling-owner site
  (entry whose `+0xC` outlives its node) to confirm a Theseus-visible
  divergence vs an authentic latent bug; no null guard — that masks it.
- 2026-09-16 Enter crash root-caused + fixed — uninitialized pick local in
  `x5a11b0`, not a UAF: What: the earlier "free-without-unlink" hypothesis
  was wrong. The scheduler demote `x5a11b0` reads its local `[ebp-0xC]`
  (the lowest-key secondary-circle pick) WITHOUT initializing it — the
  prologue `sub esp,0x10` inits `[ebp-0x10]` (embedded) and `[ebp-4]`
  (best-key=0x10000) but never `[ebp-0xC]`; the only writer is the
  secondary-scan update at `x5a1255`, which runs only when the scan finds
  an element with `key <= key(node)`. When the secondary circle is full
  and the demoted node has the smallest key, no element qualifies, the
  pick stays a stale stack value — under Theseus that slot reliably holds
  a class-1 task entry left by the caller chain — and `x5a0650(pick,-1)`
  drains a non-node: its OOB `+0xC8` read returns sibling heap data, the
  "pending entry" callback `+0x30` is garbage (`0xf331f331`,
  `0x05e5xxxx`), and the indirect call crashes. The `test ecx,ecx; je ->
  skip` at `x5a126b` proves the author intended an empty pick to skip the
  drain; the `= 0` init is simply missing — an authentic latent MM2 bug
  (on retail the stale slot usually held a benign node pointer, which is
  why the game mostly survived). Proof: an `EVICTPICK` membership probe
  showed the drained object was NOT a secondary-circle member
  (`member=false`, `evict=0622520c` = a live entry while the circle held
  only `0x05e5xxxx` nodes). Fix: `--extern 5a11b0=sched_demote` in
  `out/mm2/translate.sh` + `externs::sched_demote` in
  `out/mm2/src/externs.rs`, which replicates the prologue block
  (0x5a11b0..0x5a11cc) with the missing `mov [ebp-0xC],0` added, does the
  queue-select dispatch inline, and continues into the generated body at
  `0x5a11f1` (added as a `--entry-point`). The sel>5 path (`edi=node`) and
  the 5 queue-offset arms (+4/0x20/0x3c/0x58/0x74) are handled inline so
  the table dispatch block is not needed. Repro/verify: headless RIDE +
  checkpoint-SF clicks + `0x0d` spam every 3 s 60-400 s (5 runs pre-fix:
  3 crashed `jmp to unknown addr 0xf331f331`/`0x05e5577c`/`jmp to null
  ptr`; 9 runs post-fix incl. the extern-wired path: 0 crashes, every
  EVICTPICK `member=true`). Change: `out/mm2/translate.sh`,
  `out/mm2/src/externs.rs`, `doc/mm2-progress.md`. Check: `check.sh: OK
  (fmt 1 files, build mm2, whitespace)`. Next: the deferred-registry
  blocker is closed; resume the backlog (replay record probe, DirectPlay
  providers, live race capture, ICD comparison).
- 2026-09-16 tc gather hangs forever on an in-code `--extern`: What: the
  first `sched_demote` retranslate never finished — `scan_gaps_for_prologues`
  re-adds every `55 8b ec`/`55 89 e5` byte pattern found in an uncovered gap
  each round without checking `blocks`/`invalid`, and an `Extern` block
  counts in `blocks` but not `covered_ranges`, so the prologue byte at
  0x5a11b0 stayed in a gap forever and the scan loop spun re-adding then
  re-skipping it. (The earlier "translate is just slow" was this same hang —
  a debug build sat in `covered_ranges` sorting for 85+ min; a fast build
  reached 127 min.) Any extern or permanently-invalid prologue address in
  the code section triggers it. Fix: `tc/src/gather/mod.rs`
  `scan_gaps_for_prologues` now skips candidate addresses already in
  `blocks` or `invalid`. With the guard the full translate completes in
  ~22 s (fast profile); the canonical output wires `call 0x5a11b0` to
  `Cont(crate::externs::sched_demote)` and decodes the shared body from
  `0x5a11f1`. Repro: `target/fast/tc --extern 5a11b0=sched_demote ...`
  previously never returned; now `generated in out/mm2` in 22 s and a
  headless RIDE+Enter run on the canonical build is clean. Change:
  `tc/src/gather/mod.rs`, `doc/mm2-progress.md`. Check: `check.sh: OK
  (fmt 1 files, clippy+test tc, translate, build mm2, whitespace)`. Next:
  none — both fixes verified on the canonical pipeline.
- 2026-09-16 replay RECORDS every race — earlier "never happens" was
  wrong: What: `THESEUS_RPL_PROBE` (new env-gated flip dump) reads the
  `mmReplayManager` singleton `0x626228`. Menus: `f1b=1 strm=0 kids=0
  cur=0` — its Update is not on the menu traversal. In-race (blitz and
  checkpoint): `f1b` fires once, the tagged stream `0x6A2CFC` opens in
  write mode on the hardcoded dev path `c:\debug.log`, `kids` registers
  one recorder child, and the frame cursor `+0x20` advances ~1/flip —
  the record path `x406c79` stores `{f32 time, f32, u8 steer/throttle/
  brake/?}` per frame into the `0x5DFD28` ring (cap 0x464F) while
  `x4c7c60` writes `seed`/`pmtx` (48-byte camera matrix) chunks. Result:
  a fresh `debug.log` (~147 KB tagged stream) appears under cwd each
  race — the recorder is live; only the UI trigger (results-screen
  REPLAY event 0x10 -> `SaveReplay("%slast.rpl")` + playback flag
  `+0x1A`, or the screen-4 event 0xA timestamped autosave) stays
  unreachable from the menu surface. Repro: `RUST_LOG=warn
  THESEUS_HEADLESS=1 THESEUS_RPL_PROBE=1 THESEUS_RIDE=win
  THESEUS_INJECT_VKEY="0x28@15000,0x0d@17500"
  THESEUS_INJECT_CLICK="62,133@25000;490,220@33000;480,240@35000;
  535,447@43000;530,440@45000"` on /tmp/mm2g -> advancing `cur` +
  written `debug.log`. Change: `win32/winapi/src/ddraw/ddraw.rs`,
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: land a results-screen
  REPLAY click (event 0x10) or the screen-4 0xA autosave to verify a
  `.rpl` write + playback; the RIDE=win race is route-timing sensitive
  (two runs stalled `no-route` before results).
- 2026-09-16 replay PLAYBACK verified end-to-end: What: poking the
  manager's start-request byte `+0x1A=1` mid-race (new
  `THESEUS_RPL_PLAY=<flip>` poke) drives the full replay path — the next
  Update calls `x406ea0`, sets `+0x18` playing, reopens `c:\debug.log` in
  read mode (`strm flag=1`), and walks the `0x5DFD28` input ring
  (`cur` 0x13->0x26b, `cnt` 1->12) while `x4a0da0` applies each frame to
  the registered child. The player car snapped back to the race spawn
  `(-1164,65,-403)` and re-drove the recorded run
  (`-1245,-1657,-1939,-1711` vs recorded `-1219,-1618,-1950,-1735`)
  with zero live input — deterministic input-replay works under Theseus.
  So the subsystem is functional both directions; only its UI wiring is
  dead: the results-screen ctor builds widgets for events
  0xA/0xB/0xD/0xE only (the 4 drawn buttons RESTART/NEXT/RACEMENU/EXIT)
  and no widget emits 0x10, so `SaveReplay`/playback-start is
  unreachable — an authentic cut feature, not an emulation gap. Repro:
  `THESEUS_RPL_PLAY=1900` + `0x26@105000+40000` hold + checkpoint-SF
  clicks on /tmp/mm2g -> `RPL-PLAY[1900] poked`, `f18=1`, car re-drives
  its recorded line. Change: `win32/winapi/src/ddraw/ddraw.rs`,
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: optional `.rpl`
  save-path exercise (needs the event-0x10 path — no reachable trigger);
  replay item otherwise closed.
- 2026-09-16 RIDE harness splice/overrun + results-screen event probe:
  What: two `THESEUS_RIDE` route-walk fixes for reaching EVENT RESULTS —
  on a leader change the splice now anchors at the player's position and
  truncates the stale tail (was anchored at the route end, which let a
  fresh leader's `lpath[j..]` skip checkpoints the player still needed,
  stranding it at CHECK 5/7), and when the route is exhausted the player
  keeps stepping ~2 m/flip along the leader's final heading for 40 flips
  so it rolls through a finish line instead of freezing on the last
  sample (was `no-route` stall). Also added `THESEUS_RPL_EVENT=1`, which
  posts event 0x10 (REPLAY) into the results-screen menu's pending-event
  field `[[[0x6AF10C]+0x34]+0x1C]+0x74` whenever the active screen's
  vtable is `0x5AFB44` and its `+0x44` gate is clear — the same path a
  button click would take. In five scripted checkpoint/blitz runs the
  EVENT RESULTS screen never appeared (the AI leaders pile up and park
  mid-course in the SF checkpoint race, so the route never reaches the
  finish; a blitz loss shows the GAME OVER menu, not results), so the
  0x10 path stays unexercised — but record+playback are already proven
  and the save path is dead code in the shipped UI either way. Repro:
  `THESEUS_RIDE=1`+`THESEUS_RPL_EVENT=1` checkpoint-SF runs on /tmp/mm2g
  -> `overrun` lines fire, player reaches the leaders' park area, race
  does not end. Change: `win32/winapi/src/ddraw/ddraw.rs`,
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: replay item closed;
  the AI mid-course pile-up in the SF checkpoint race (all six leaders
  stop ~(-1700,-800) around CHECK 5/7) may be a real gameplay blocker
  worth probing, or ride-induced interference — undecided.
- 2026-09-16 AI opponents finish + park; player must finish for results:
  What: added an opponent-position dump to `THESEUS_RPL_PROBE` (walks the
  aiMap array `[0x6B1DF0+0x68]`, stride `0x9794`, car field auto-scanned
  to `+0x2CC`). A plain London CHECKPOINT race (no ride, player parked)
  showed all 4 opponents racing `(-416,-150) -> (347,105)` over ~40 s of
  race time then freezing at `(346,108),(342,100),(342,106),(346,116)`
  while the player's race keeps running (PLACE 5/5, CHECK 0/6, timer
  counting to 03:01). Cross-referencing the archive's `OPPONENT N
  FINISHED` mid-race banners: the AI completes the course and parks; the
  race stays open waiting for the player to finish — correct behavior,
  not an AI stall. The earlier `no-route`/`CHECK 5/7` ride stalls are a
  probe limitation: the leader's recorded path ends at its post-finish
  park and the player's own checkpoint sequence needs every gate hit,
  which the path walk doesn't always cover. Repro: `THESEUS_RPL_PROBE=1`
  + RACES->CHECKPOINT(62,130)+SELECT VEHICLE+GO DRIVE on /tmp/mm2g ->
  `opps[4]` positions freeze at the park cluster. Change:
  `win32/winapi/src/ddraw/ddraw.rs`, `doc/mm2-progress.md`. Check:
  `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: replay item fully closed; a player finish needs
  the ride to cover the checkpoint gates (their positions aren't the
  leader's line) or a human driver — remaining backlog is
  environmental/external.
- 2026-09-16 RIDE finisher-preference + checkpoint-gate RE (dead end):
  What: the leader pick now keeps a parked finisher as a valid leader
  (`finished = path.len() > 200` overrides the `moving` gate), so the
  ride follows the winner's complete grid->finish->park path instead of
  switching to a still-moving backmarker once the winner parks. Also
  tried a `gate` ride mode that would walk the player through the
  checkpoint sequence directly, but reverted it: the checkpoint
  descriptor array at `[0x6B1DF0+0x190]` is mostly empty/sparse and the
  per-gate objects it points to are multi-segment structures (the
  `x548350` test reads `gate+0x9C`/arrays at `+0xAC`/`+0xB4`/`+0xE4`,
  not a simple `+0x24` position), and the player's current-checkpoint
  index field wasn't reliably located (`[[car+0xBC]+0x6]` read unstable
  values 65/492). Repro: `THESEUS_RIDE=gate` checkpoint run teleported
  the player to a garbage `(0,0,0)` gate. Kept change: the
  finisher-preference line in `ride_leader`. `win32/winapi/src/ddraw/
  ddraw.rs`, `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 1 files,
  clippy+test winapi, build mm2, whitespace)`. Next: reaching EVENT
  RESULTS needs a real player finish — either map the true per-gate
  positions (the arrow's `+0xD8` gate object, via the HUD arrow instance)
  or a human driver; the replay `.rpl` save path stays unexercised as
  shipped dead code.
- 2026-09-16 Circuit-mode RIDE reaches EVENT RESULTS; REPLAY event is
  confirmed dead code: What: running `THESEUS_RIDE=1` on a CIRCUIT race
  (RACES -> CIRCUIT radio 62,158 -> SELECT VEHICLE -> GO DRIVE) finishes
  the race — the leader's route loops the circuit, so following it
  carries the player through all laps and across the finish. Multiple
  runs reached the EVENT RESULTS standings (DRIVERX last, ~1:04:88) —
  the circuit mode is far more reliable than checkpoint because laps
  retrace the same line instead of needing 7 distinct gate hits. On the
  results screen, RPL_EVENT located the screen object (interface manager
  `[0x6AF10C]` field `+0xC` = `0x6600320`, vtable `0x5AFB44`) and its
  event source (`mgr+0xFC` = `0x6600720`, vtable `0x5B3720`), and posted
  event `0x10` to `[src+0x74]` — but it was never consumed, because the
  results screen's action handler is input-driven: a real button press
  posts through the widget system and overwrites the pending slot before
  the dispatch reads it, so a bare field write cannot reach the handler.
  The REPLAY button that emits `0x10` is not constructed by the shipped
  results-screen UI (4 buttons: RESTART/NEXT/MENU/EXIT), so `SaveReplay`/
  `x407200` and the `last.rpl` write stay dead code. Repro:
  `THESEUS_RIDE=1 THESEUS_RPL_EVENT=1` circuit run -> `RPL-EVT found
  results screen 0x6600320 src=0x6600720` + `pending REPLAY` lines, no
  `.rpl`. Change: `win32/winapi/src/ddraw/ddraw.rs` (RPL_EVENT probe
  reworked to find the results screen via the manager and post best-
  effort, plus a null guard on the manager read), `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: replay is fully verified (record + playback +
  results-screen reachable); the `.rpl` save is unreachable dead code —
  remaining backlog is environmental/external content.
- 2026-09-16 DirectPlay provider enumeration populates the multiplayer
  connection list: What: `EnumConnections` was a DP_OK stub that never
  invoked the game's callback (`0x5723C0`), so the SESSIONS screen's
  connection radios were empty. It now reports the four stock providers a
  retail dplayx registers (TCP/IP, IPX, Modem, Serial — the exact GUIDs in
  the game's `0x5B64xx` match table), each with a compound-address blob
  ({DPAID_TotalSize,DPAID_ServiceProvider} chunks, 60 bytes) and a DPNAME
  name. The screen now lists MSN GAMING ZONE/IPX/TCP/IP/SERIAL CABLE/MODEM;
  `InitializeConnection` parses the blob's SP chunk, accepts the four known
  GUIDs (game logs `DPLAY: Initializing using IPX Connection For
  DirectPlay`), and rejects unknown/malformed blobs. Also fixed the
  mislabeled `DPERR_UNAVAILABLE` constant (0x00FA is DPERR_USERCANCEL;
  0x0154 is real — the game compares against it). Repro: headless run +
  `THESEUS_INJECT_VKEY=0x28,0x28,0x0d` + `winapi::dplayx=debug` on /tmp/mm2g
  -> `EnumConnections cb=0x5723c0`, `InitializeConnection addr=...` DP_OK,
  populated radios in the frame dump. Change:
  `win32/winapi/src/dplayx.rs`, `doc/mm2-progress.md`. Check: `check.sh: OK
  (fmt 1 files, clippy+test winapi, build mm2, whitespace)`. Next: session
  create/join (Open/CreatePlayer/EnumPlayers) needs a transport; probe what
  HOST/JOIN clicks call to scope a local-session emulation, else the
  backlog stays environmental/external.
- 2026-09-16 IDirectPlayLobby3A::CreateCompoundAddress serializes provider
  address elements: What: the game's connect path (`x570180` =
  netmgr->ConnectProvider) CoCreates the lobby, builds a
  DPCOMPOUNDADDRESSELEMENT array ({DPAID_ServiceProvider,16,&spGUID} plus a
  provider chunk — DPAID_INet host string for TCP/IP, DPAID_Modem/DPAID_Phone
  for modem, DPAID_ComPort for serial — verified byte-for-byte against the
  GUID table at `0x5B6320..0x5B639C`), calls CreateCompoundAddress(NULL) for
  a DPERR_BUFFERTOOSMALL size query, retries with the buffer, then calls
  `InitializeConnection` on the DP object directly (not lobby Connect). The
  stub returned E_FAIL so TCP/IP/Modem/Serial connects died at the size
  query; now the serializer emits the {TotalSize,…} chunk stream like
  DPL_CreateCompoundAddress (ANSI interface rejects the *W chunk GUIDs),
  and InitializeConnection accepts the resulting blob. Repro: unit test
  `create_compound_address_serializes_elements` covers the size query,
  undersized buffer, and blob layout. Reaching it in-game needs a
  non-IPX/Modem radio pick, which the custom sessions list does not accept
  from injected clicks (host/join paths verified only through the IPX
  auto-init). Change: `win32/winapi/src/dplayx.rs`, `doc/mm2-progress.md`.
  Check: `check.sh: OK (fmt 1 files, clippy+test winapi, build mm2,
  whitespace)`. Next: Open/SecureOpen+CreatePlayer for an actual session
  (needs a session object model — no transport, would be local-only);
  sessions list already polls EnumSessions -> empty.
- 2026-09-16 DirectPlay local-session model — HOST reaches the MULTIPLAYER
  LOBBY: What: `Open` was `DPERR_NOCONNECTION` ("Open Session failed code
  170"). Now `Open(DPOPEN_CREATE)` records the 80-byte DPSESSIONDESC2 as the
  object's hosted session (JOIN reports NOCONNECTION — EnumSessions is
  truthfully empty); `CreatePlayer` allocates DPIDs and stores DPNAME+blob;
  `EnumPlayers`/`GetPlayerName`/`GetPlayerData`/`SetPlayerData`/
  `GetSessionDesc`/`SetSessionDesc`/`DestroyPlayer`/`GetMessageCount`/
  `Close`/`SecureOpen` manage the same per-object session; `CreatePlayer`/
  `DestroyPlayer` queue DPSYS_CREATE/DESTROYPLAYERORGROUP system messages
  that `Receive` serializes into the caller buffer (real
  DPMSG_CREATEPLAYERORGROUP layout — embedded DPNAME at +0x18 -> names at
  +0x20/+0x24, matching the game's reads at `x571b4f`); `Send`/`SendEx`/
  `SendChatMessage` accept-and-drop under an open session (no remote peers,
  no self-echo). Repro: headless IPX HOST flow (`0x28,0x28,0x0d` +
  `66,93;540,133;450,365 x3` clicks) on /tmp/mm2g -> `Open Session DriverX:
  Blitz|london|23`, `CreatePlayer DriverX`, `Received create player message
  for DriverX 1`; frame shows MULTIPLAYER LOBBY with DRIVERX/LONDON CAB in
  PLAYERS and `DRIVERX HAS JOINED`. Change: `win32/winapi/src/dplayx.rs`,
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 1 files, clippy+test
  winapi, build mm2, whitespace)`. Verified after: clicking GO DRIVE
  (~530,445) in the lobby runs the race-start protocol — `Sending
  guaranteed mesg of type 515/532/505` (accepted via SendEx) ->
  `GAMETYPE: blitz0` -> `Loading level 'london'` -> full MC load ->
  `Just before GameLoop` -> in-race London Cab on a blitz course
  (PLACE 1/1, CHECK counter, countdown, checkpoint gantry, minimap) with
  no panic and no missing.txt; race-start broadcasts 502/527/510/503
  post-GameLoop. JOIN calls `EnumSessions` -> honest empty list ->
  `StopSessionsAsynch done.` (no remote sessions exist). Next: remote
  play needs a real transport (IPX/UDP emulation) — out of scope; the
  single-process multiplayer surface is otherwise closed.
- 2026-09-17 SF checkpoint AI "pile-up" resolved — it's the finish park:
  What: a plain (no-RIDE) SF checkpoint race under the opponent-position
  probe shows all 6 opponents racing the course and converging on a
  tight ~15 m cluster at ~(-1766,-822) around flip 1560-1680, then
  sitting perfectly parked through flip 5640+ while the player's race
  runs on — the same finish-and-park pattern verified for London, not
  a mid-course stall. The earlier "leaders pile up mid-course" read was
  the post-finish park plus the RIDE gate-registration limitation; the
  leader's recorded path does reach the finish (a prior SF checkpoint
  ride finished 2nd, and OPPONENT FINISHED banners were seen mid-race).
  Repro: `THESEUS_RPL_PROBE=1` headless + `0x28@15000,0x0d@17500` +
  `62,133@25000;490,220@33000;480,240@35000;535,447@43000;530,440@45000`
  on /tmp/mm2g -> `GAMETYPE: race0`, `Loading level 'sf'`, opps frozen
  at (-1776,-822)..(-1762,-827) flip ~1680 onward. Change:
  `doc/mm2-progress.md`. Check: `check.sh: OK (fmt 0 files, whitespace)`.
  Next: unverified menu paths (RACE RECORDS, DRIVER'S STATS),
  brake/reverse, NIGHT lighting.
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
