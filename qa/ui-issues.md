# UI issues — baseline, by owner

Date: 2027-01-01. QA worktree `wt-ui-qa` / `ui-qa` / `a2362b9`. Blood 0.0.30.

No production files were edited. Counts below are open issues, not passes.

Severity: **blocker** = rebuild cannot claim the inventory/spec; **major** = control missing, unreachable, or dishonest; **minor** = chrome/copy/target size.

Status of each issue: **probado** unless marked otherwise.

## Counts

| Owner | Issues | Blockers |
|---|---|---|
| Agent 1 Render | 8 | 3 |
| Agent 2 Components | 9 | 3 |
| Agent 3 Screens | 24 | 8 |
| Coordinator | 7 | 3 |
| **Total** | **48** | **17** |

---

## Agent 1 — Render

Files: `font.rs`, `x11.rs`, `win32.rs`, `wayland.rs`, `scale.rs`, `preview.rs`, `icons.rs`, `freetype.rs`, `nodal/paint.rs`

### R1 — blocker — FreeType / scale / preview / icons / Wayland files absent
**probado** (tree listing). Rebuild render modules are not on this baseline tree.

### R2 — blocker — no DPI query; present 1:1
**probado** on X11: window 1280×720, first present 921600 pixels, no scale path. `win32.rs` has no `GetDpiForWindow`. Session is Wayland; app is an X11 client. HiDPI sharpness **sin probar** by image, but the 1:1 path is confirmed.

### R3 — blocker — text raster is integer outline + hard threshold
**probado** in `font.rs` (`coverage` threshold, `PX_*` 11–15). Spec asks 12–22 px roles and later FreeType. Casual commands still emit height 14.

### R4 — major — Latin-1 normalize strips accents
**probado** in `font.rs` `normalize`: `á`→`a`, `ñ`→`n`. Lite can draw Spanish only as unaccented ASCII. Casual never gets those bytes (see S1).

### R5 — major — Lite port hit 11×11, spec wants 20 hit / 32 min target
**probado** in `nodal/graph.rs` (`Area(x-5,y-5,11,11)`). Casual ports are 8×8 (`design.blood`).

### R6 — major — window title still old chrome flags
**probado**: live titles contain `MODO NODOS | RUIDO SI | TRAMA SI | MOCK NO` from `x11.rs` / `win32.rs`.

### R7 — major — preview blit nearest-neighbour after 320 cap
**probado** in code: `ui-core` `PREVIEW_MAX_*=320`, `design.rs` kind 5 calls `draw_preview_monitor`, `mod.rs` nearest stretch. Live preview quality **sin probar** (no image analysis). Portal permission often stayed pending, so a real frame was not confirmed.

### R8 — minor — Win32 walk
**sin probar** on this Linux host. Code review only: same 1280×720 create, same title format, no DPI.

---

## Agent 2 — Components and themes

Files: `theme.rs`, `tokens.rs`, `components.rs`, `chrome.rs`, `theme.blood`, `tokens.blood`

### C1 — blocker — spec token files missing
**probado**. `tokens.rs`, `components.rs`, `tokens.blood` are absent.

### C2 — blocker — casual palette is cream/coral, not spec tokens
**probado** in `design.blood`: bg `0xf3ebdd`, accent cobalt, coral live/record, drop `shadow()`. Spec light bg is `#F4EFE6`, accent `#1F4FD6`, no shadows.

### C3 — blocker — Lite Blood theme is gold/obsidian and undersized
**probado** in `theme.blood`: bg `0x121418`, accent `0xe0a14a`, title 13, button 24, node 104×34, `port_hit` 7. Spec button height 36, node 88×160 min, port hit 20.

### C4 — major — `theme.rs` built-ins are the four Lite themes
**probado**: Obsidian, Warm Graphite, Mineral Sage, Alabaster Light. They do not map to spec section 3 tokens. Live token editor **missing**.

### C5 — major — casual controls lack hover / focus / disabled / loading / error chrome
**probado** in code: casual raster draws fill + 2 px border. Disabled hits become 0 with muted text in a few modals, not `disabled_fill`. Lite has hover fill only.

### C6 — major — Lite hit targets below 32×32
**probado** in Lite paint/layout: top buttons 24 px, library tabs 22 px, monitor chips 18 px, mix strip 20 px, inspector steps 14 px.

### C7 — major — Lite inspector step track is always half-filled
**probado** in `inspector.rs`: fill width `track.2 / 2`. `-`/`+` are real.

### C8 — minor — Lite `fit_label` truncates with a trailing `.`
**probado** in `paint.rs`. Long library/theme names lose the tail. Live long-name paint **sin probar** by image.

### C9 — minor — casual theme toggle is local cream/charcoal only
**probado**: action 40 flips `state[7]` bit 0. No `.lct` catalog on casual.

---

## Agent 3 — Screens and flows

Files: `design.blood`, `design.rs`, `interaction.rs`, `screens.rs`, `nodal/mod.rs`, `layout.rs`, `graph.rs`, `inspector.rs`, `blood_studio.rs`

### S1 — blocker — casual ABI strips non-ASCII to `?`
**probado** in `design.blood` `glyph` and `design.rs` ASCII filter. Tests assert `ñ` → 63. Live accented rename **sin probar**; the sanitizer is unconditional.

### S2 — blocker — Fuentes list clips with no scroll
**probado** live: 1280×720 shows 3 of 6 default nodes; 960×540 shows 0 source rows (clicks hit Anadir). Extra sources vanish.

### S3 — blocker — casual inspector has no parameter rows
**probado**: live inspector is name + Abrir LUT + Saltar nodo + “Lo avanzado aparece al pedirlo.” Engine `inspector_rows` already has crop/LUT/encoder/widget fields.

### S4 — blocker — casual missing scene CRUD, search, drag, groups, disconnect
**probado**: no create/rename/duplicate scene controls; Tab opens 6-kind modal; cards are grid + pan X; Alt+click did not disconnect. Lite still has scene duplicate/rename, drag, search.

### S5 — blocker — casual studio is incomplete vs inventory
**probado** missing on casual: system mixer, widgets other than Texto, encoder rows, guides, dual viewer, 16:9/9:16, monitor inspect modes, fullscreen, 100% monitor. Lite still holds many of these.

### S6 — major — fake / decorative casual chrome
**probado**: every live card prints “Nodo listo”; Mapa click pans right (action 28); v2 demo still draws fake Estudio/Entrevista when not live.

### S7 — major — FADE, EMITIR, Escala, LUT A/B refuse
**probado** live titles/errors. Hits exist except Escala/A/B which use hit 0.

### S8 — major — casual ignores Lite keys and pointer gestures
**probado**: `1`/`2` no event; wheel no event; middle pan no event; right click no-op. Stdout still advertises those Lite shortcuts.

### S9 — major — PREVIEW/PROGRAM wells are not hit targets
**probado**: clicks produced no event. `design.rs` kind 5 blits and does not push hit regions.

### S10 — major — casual labels use kind ids, not node titles
**probado**: selecting a fuente titled the window `PANTALLA` / `MIC ALSA`, while `design.rs` sends `node.kind.name()` (`wayland-portal`, `alsa-audio`) into the list/cards.

### S11 — major — first-use is a four-step sentence
**probado**: startup modal state 4, copy `1 Fuente 2 Preview 3 Cortar 4 Grabar`. Not a guided flow.

### S12 — major — empty lists have no empty state
**probado**: after deletes, fuentes clicks did nothing and no empty copy/action appeared. Lite library can show `Sin resultados`.

### S13 — major — long casual strings clip; error slot is `width-800`
**probado** in layout code. Live long portal/OAuth titles appeared. Glyph clip **sin probar** by image.

### S14 — major — Lite Esc quits the app
**probado**: Lite `Key::Escape` → `UiEvent::Quit`. Casual Esc closes the modal. First Lite walk exited on Esc.

### S15 — major — Lite F-keys do not match casual help
**probado** in `interaction.rs`: Lite F1 SaveLayout, F2 dither, F3 noise, F4 mock. Casual F1 help, F2 login, F3 keys, F4 LUT.

### S16 — major — Lite mix strip under inspector is miswired
**probado** live: `S` → Mic solo; `-` → Master −1 dB; `+` → System +1 dB. MIC/SYS/OUT mutes themselves work.

### S17 — major — Lite inspector drops rows when the panel is short
**probado** in `inspector.rs` (`break` if `row_y + row_height > panel.bottom() - 30`). Live clip of a long capture list **sin probar**.

### S18 — major — Lite right click opens search, not a node menu
**probado**: right click → palette `escribe para buscar`.

### S19 — minor — Lite top bar can hide Guardar/Deshacer/Rehacer
**probado** in `nodal/mod.rs` `show_save/undo/redo`. Tight-width live hide **sin probar**.

### S20 — minor — Lite library tabs are 3×2 in a 220–280 px panel
**probado** in code. Label clip **sin probar** by image.

### S21 — minor — pan Y forced to 0
**probado** in `blood_studio.rs` `SetGraphViewport { pan_y: 0 }`.

### S22 — minor — login modal packs 8 actions in 292 px
**probado** layout. At 1280 it opened; 960 login open **probado** via F2. Pixel overflow **sin probar**.

### S23 — minor — help modal is static shortcut text
**probado**: F1/Ayuda opens state 4-style help; no editor.

### S24 — screens.rs absent
**probado**. Optional aggregator not created yet.

---

## Coordinator

Files QA must not edit, reported here so merge owners see them.

### K1 — blocker — `MoveSource` / `ResizeSource` / `SetSourceVisible` dropped
**probado** in `main.rs` (`=> {}`). Casual has no transform UI.

### K2 — blocker — preview snapshots capped at 320
**probado** in `ui-core`. Combined with R7.

### K3 — blocker — recording/preview portal often never completes
**probado** live: ScreenCast `Start` waits; later `timed out waiting for portal Response`; another stop `portal request was cancelled`. Casual Grabar did start once when a portal node was on PROGRAM. This blocks honest preview/record QA on this host.

### K4 — major — casual headless is not a native-window walk
**probado**: `--headless` printed `Blood studio: engine snapshot rendered headlessly`. That smoke path does not exercise X11 hits, resize, or modal titles.

### K5 — major — stdout banner advertises Lite shortcuts on casual
**probado** at launch.

### K6 — major — Lite quit can detach a still-running recorder
**probado**: `recording still running after 3 s ... detaching thread`.

### K7 — minor — `mod.rs` still owns preview blit and backend dispatch
**probado**. Split to `preview.rs` has not landed.

---

## Blockers (short)

1. Casual non-ASCII → `?` (S1, R4).
2. Casual Fuentes unreachable at 960×540 and clipped at 1280 (S2).
3. Casual inspector cannot edit node params (S3).
4. Casual missing inventory flows that Lite still has (S4, S5).
5. No FreeType / DPI / Wayland / scale modules (R1–R3).
6. Spec tokens/components not in tree (C1–C3).
7. Preview 320 + nearest blit (R7, K2).
8. Source transform events dropped (K1).
9. Portal capture timeout on this host (K3).

## Untested / pending (do not treat as pass)

- Win32 native walk
- ARM64
- Pixel sharpness, accent glyphs, overlap
- Lite theme switch/save completion
- Lite CreateScene `+`
- Lite 9:16 and Monitor Final
- Lite inspector clip with a capture node at 960×540
- Casual 1600×900 fuentes overflow after the graph was mutated
- Real preview frames after portal grant
- EMITIR to any platform (intentionally not attempted)
