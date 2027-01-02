# LiuCast UI walk — baseline QA

Date: 2027-01-01. Agent: QA (Agent 4). Worktree: `/home/marcy/Desktop/liucast test/wt-ui-qa`. Branch: `ui-qa`. HEAD: `a2362b9`. Blood: 0.0.30.

This is a **baseline pass** of the current UI. Production sources were not edited. Capture bitmaps were not opened or analyzed. Judgment uses live-window geometry, window titles, X11 hit logs, and source.

Legend: **probado** = exercised on the native window or confirmed by a matching log/event. **sin probar** = not exercised. **pendiente** = known gap, not closed.

## Environment

| Item | Value |
|---|---|
| Session | Wayland (`XDG_SESSION_TYPE=wayland`), app backend **X11** (`DISPLAY=:0`, XWayland) |
| Screen | 2560×1440, reported 96 dpi |
| Default window | 1280×720, created and presented |
| Isolated config | `XDG_CONFIG_HOME=/tmp/liucast-qa-ui/config` |
| Other trees | User checkout and sibling UI worktrees were not modified. No foreign LiuCast window was running at start. |
| Images | None captured. None opened. |

Headless (`liucast ui --headless`) ran and is **not** a substitute for the native walk. Casual headless printed `Blood studio: engine snapshot rendered headlessly`. Lite headless mock ran a 200 ms stability loop.

`cargo test -p liucast-ui --offline --lib`: **45 passed, 0 failed, 3 ignored**. Passing unit tests do not close the live issues below.

## Shells walked

1. Default casual studio: `./target/debug/liucast ui --workspace qa-walk`
2. Studio Lite: `./target/debug/liucast ui --studio-lite --workspace qa-lite` then `qa-lite2`

Win32: **sin probar** (Linux host). Native Wayland backend: **missing**. ARM64: **sin probar**.

## Casual studio — control walk at 1280×720

Window title on first present:

`LiuCast | INICIO: configura una fuente real y pulsa CORTAR antes de GRABAR | MODO NODOS | RUIDO SI | TRAMA SI | MOCK NO`

Geometry: `1280x720`. First present log: `1280x720 921600 pixels`.

| Control | Result | Evidence |
|---|---|---|
| First-use modal Volver / hit 24 | **probado** | `DesignAction { action: 24 }` |
| PREVIEW well click | **probado** no-op | ButtonPress `200,140`; no event; kind 5 does not enter the hitmap |
| PROGRAMA well click | **probado** no-op | ButtonPress `1000,140`; no event |
| Cortar / F6 | **probado** | action 1; title `CUT: PREVIEW -> PROGRAM` |
| Fundido | **probado** disabled path | action 2; `FADE NO DISPONIBLE...` |
| Tema oscuro/claro | **probado** | action 40 |
| Entrar / F2 | **probado** | action 20; OAuth status, IDs not ready |
| Claves / F3 | **probado** | action 21; masked entry; Esc discarded without save |
| Ayuda / F1 | **probado** | action 23 |
| Esc closes casual modal | **probado** | action 24 |
| Scene row Main | **probado** | action 29 |
| Scene page `>` with 1 scene | **probado** disabled | ButtonPress `200,278`; no event |
| Fuentes rows 0–2 | **probado** | actions 10–12; titles PANTALLA / MIC ALSA / COLOR/TRAMA |
| Fuentes row 3 at 1280 | **probado** hidden | ButtonPress `80,550`; no event; default graph has 6 nodes |
| Anadir fuente / Tab / Anadir | **probado** | action 31 |
| Add Pantalla | **probado** | action 70; `PORTAL WAYLAND anadido` |
| Add Escala | **probado** disabled | hit 0; click produced no action 71 |
| Add LUT / Texto / Mezcla / Salida | **probado** | actions 72–75 |
| Deshacer / Rehacer / Ctrl+Z / Ctrl+Y | **probado** | actions 66/67 |
| Zoom `+` `-` and keys | **probado** | actions 25/26 |
| Pan `<` `>` and `h`/`l` | **probado** | actions 27/28 |
| Antes / Sigue | **probado** | actions 91/90 |
| Mapa | **probado** fake | click emitted pan-right action 28 |
| Node card select | **probado** | action 10 |
| Ports connect | **probado** | actions 108 then 100; loop rejected |
| Disconnect gesture | **probado** missing | Alt+click produced no disconnect event |
| Abrir LUT / F4 with LUT selected | **probado** | action 22 |
| F4 without LUT | **probado** | `BLOOD: selecciona un nodo LUT` |
| LUT − + tetra Orden espacios Cancelar Quitar | **probado** | actions 98/99/200/202/203/204/24/97 |
| Comparar A/B | **probado** disabled | LUT open; ButtonPress `760,350`; no DesignAction. `design.blood` draws hit 0 |
| Saltar nodo / `b` | **probado** | action 68; `BYPASS nodo 8 ON` |
| Mixer Micro/Master mute and ± | **probado** | actions 80/81/83–86 |
| System mute/meter | **probado** missing | no casual control |
| Grabar / F5 | **probado** | action 3; recording started, then stop requested |
| Emitir | **probado** disabled | action 4; `EMITIR deshabilitado...` |
| Ctrl+S | **probado** | action 94 |
| Delete | **probado** | action 82 |
| Keys `1`/`2` | **probado** missing | keys sent; title unchanged; no canvas event |
| Wheel / middle pan | **probado** ignored | ButtonPress button 4 and 2 at `500,450`; no viewport event |
| Right click | **probado** no-op | ButtonPress button 3 at `500,450`; no event |
| Splitter left | **probado** | action 50; layout saved under isolated config |
| Login Borrar Twitch/YouTube | **probado** | forget confirm; Esc cancelled; no credentials deleted |
| Login Mas opciones | **probado** | public-ID form; Esc cancelled |
| Login Entrar Twitch/YouTube | **probado** as disabled | ButtonPress `500,356` / `750,356`; no action 60/61; title stayed on public-ID prompt |
| Login Restaurar, Renovar | **probado** as disabled/no-op | title stayed on public-ID prompt; no action 230/231/240/241 |
| Keys Twitch/YouTube/RTMP | **probado** | titles `destino sin cambios` / `campo vaciado` |
| Empty fuentes after deletes | **probado** | Delete with no selection: `sin nodos seleccionados`; no empty-state action |
| Long status/error | **probado** in title/status strings | portal timeout and OAuth strings; pixel clip **sin probar** (no image analysis) |
| Accented scene/node names | **sin probar** live | casual ABI maps non-ASCII to `?` in code |
| Windows capture of new studio | **sin probar** | Linux host |

Stdout banner still lists Lite shortcuts (`Tab buscar nodos, rueda zoom, boton central paneo, Ctrl+G...`) while casual ignores wheel, middle pan, Ctrl+G, and `1`/`2`.

## Casual sizes

| Size | Result |
|---|---|
| 1280×720 | **probado**. Default present. |
| 960×540 | **probado**. Scene row still hittable (action 29). Fuentes band clicks all hit **Anadir fuente** (action 31) at y=392/400/410. Zero source rows. Fundido still fires. |
| 1600×900 | **probado** resize log. Fuente overflow with a populated page: **sin probar** after later graph mutation. |
| 1920×1080 | **probado** resize log. |
| Request below min (800×500) | **sin probar**. Min hints are 960×540 in `x11.rs`; a live 800 request was not re-logged in this pass. |
| Large resize | **probado**. Window reached **2560×1382**. A 3840×2160 present was not observed. |
| 125/150/175/200% UI scale | **sin probar**. No scale control; present is 1:1. |

## Studio Lite — control walk

First present: 1280×720 X11. Title still uses `MODO NODOS | RUIDO SI | TRAMA SI | MOCK NO`.

| Control | Result | Evidence |
|---|---|---|
| EMITIR | **probado** wired | `UiEvent::Emit`; `sin salidas listas activadas` |
| Grabar / Detener | **probado** | StartRecording / StopRecording |
| Library tabs Fuentes/Efectos/Audio/Widgets | **probado** | SetPaletteCategory |
| Search / right click | **probado** | right click opened palette search, not a node menu |
| Scene duplicate / rename | **probado** | DuplicateScene; rename `Main` → `Maina` |
| Scene `+` create | **sin probar** | later clicks landed while search owned input |
| Palette add portal | **probado** | PaletteAdd WaylandPortal |
| Node select + drag | **probado** | SelectNode + Begin/EndNodeDrag |
| Inspector Text widget rows | **probado** | Mock toggle, Text focus, SafeSnap |
| Mix strip MIC/SYS/OUT | **probado** | ToggleMute Mic/System/Master |
| Mix strip `S` | **probado** miswired | ToggleSolo(Mic) only |
| Mix strip `-` | **probado** miswired | ChannelGainDelta Master −1 |
| Mix strip `+` | **probado** miswired | ChannelGainDelta System +1 |
| Audio page MIC/SYS/OUT mute and Mic solo | **probado** | mute/solo events |
| Salidas Cfg Twitch | **probado** | OpenConfigModule(Twitch) |
| Monitor Widget / Nodo | **probado** | StudioControl Monitor |
| Guias | **probado** | ToggleGuides |
| Canvas 16:9 button | **probado** | SelectCanvas(1) |
| Canvas 9:16 / keys `1` `2` | **sin probar** | later keys arrived while palette was open; 9:16 click missed |
| Monitor Final | **sin probar** | click missed |
| Dual / Expandir | **probado** as ButtonPress only | chrome-local; no engine event; visual result **sin probar** |
| Pages ESCENAS/NODOS/AUDIO/SALIDAS | **probado** as ButtonPress only | chrome-local `set_page`; visual result **sin probar** |
| Theme menu / Guardar tema | **sin probar** as completed switch | later clicks while palette open |
| Wheel zoom | **probado** | `SetGraphViewport { zoom_percent: 110, pan_x: 25, pan_y: 33 }` |
| Esc | **probado** | `UiEvent::Quit` — closes the app |
| F1 | **sin probar** on second session | Lite maps F1 to SaveLayout, not help |
| Inspector crop/encoder rows on capture | **sin probar** live | code lists 11 capture rows; clip rule exists |
| 960×540 Lite | **probado** resize | page/top clicks while palette open: **sin probar** |
| Empty library search | **sin probar** | |
| Long Lite labels | **probado** in code | `fit_label` truncates with `.` |

Lite shutdown after Esc: recording thread still running after 3 s; log `detaching thread`.

## Missing rebuild files (baseline)

Absent on this tree: `scale.rs`, `preview.rs`, `icons.rs`, `wayland.rs`, `freetype.rs`, `tokens.rs`, `components.rs`, `screens.rs`, `tokens.blood`.

## Status summary

- Native casual walk at 1280×720: **probado** for the wired casual controls listed above.
- Native Lite walk at 1280×720: **probado** for the controls listed; several Lite chrome items remain **sin probar**.
- Headless: **probado** as smoke only.
- Image analysis: not done, by rule.
- Production UI files: unchanged.
