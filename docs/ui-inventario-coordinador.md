# LiuCast UI rebuild — coordinator prep

Date: 2027-01-01. Scope: inventory and partition only. No UI implementation in this document’s authoring pass.

Rules observed: no image analysis, no `.ok`, no push, no secrets, no real-platform emit, no user-file deletes.

---

## 1. Repo state

### Checkouts

| Tree | Path | Branch | HEAD | Dirty |
|---|---|---|---|---|
| User checkout | `/home/marcy/Desktop/liucast test/liucast` | `ui-nueva-casual` | `f00644d` (same as `main`) | Yes. Uncommitted UI + mixed engine files |
| Integration | `/home/marcy/Desktop/liucast test/wt-integracion-blood` | `integracion-blood` | `a2362b9` | Clean |

Other worktrees exist (`wt-blood-migracion`, `wt-mig-a-pura`, `wt-mig-b-media`, `wt-qa-modulos`, `wt-qa-pruebas`). They are not the live UI tree.

`PROGRESO-ui.md` does **not** exist in the user checkout, nearby worktrees, or `/home/marcy/Desktop/liucast test`.

### Where the live UI code actually is

The **casual studio UI sources are byte-identical** between the user checkout and `wt-integracion-blood`:

- `crates/ui/**`
- `blood/core/design.blood`, `theme.blood`, `catalog.blood`, `tools.blood`, `core.blood`, `graph.blood`, `studio.blood`, `package.blood`

On `ui-nueva-casual` those files are **uncommitted** on top of `f00644d`. On `integracion-blood` the same UI files are already in the tree, plus extra Blood migration files (`config.blood`, `nodes.blood`, `presets.blood`) that the user checkout does not have.

Engine files that **differ**:

- `blood/workspace.blood` — user `0.0.23`, integration `0.0.30`
- `crates/blood/src/lib.rs`
- `crates/graph/src/lib.rs`
- `crates/video/src/key.rs`

Same on both trees: `crates/app/src/main.rs`, `blood_studio.rs`, `record_live.rs`, `crates/ui-core/src/lib.rs`.

**Coordinator rule:** treat the **user checkout** as the UI source of truth for the rebuild. Do not start UI worktrees from `integracion-blood` without first deciding whether the rebuild also takes Blood 0.0.30. Mixing 0.0.23 UI Blood with 0.0.30 engine Blood is a coordinator decision, not an agent decision.

### Dirty files on `ui-nueva-casual`

Modified:

- `Cargo.lock`, `PROGRESO.md`
- `blood/core/design.blood`, `blood/probe/probe.blood`, `blood/probe-win/probe.blood`
- `crates/app/src/blood_studio.rs`, `main.rs`, `record_live.rs`
- `crates/blood/build.rs`, `crates/blood/src/lib.rs`
- `crates/graph/src/lib.rs`, `crates/ui-core/src/lib.rs`
- `crates/ui/Cargo.toml`
- `crates/ui/src/native/design.rs`, `font.rs`, `interaction.rs`, `mod.rs`, `win32.rs`, `x11.rs`
- deleted `crates/ui/src/native/nodal.rs`
- `crates/video/src/key.rs`, `crates/video/src/lib.rs`
- `docs/blood-rust-boundary.md`, `docs/phase2-nodal-editor.md`

Untracked:

- `blood/core/catalog.blood`, `theme.blood`, `tools.blood`
- `crates/ui/src/native/chrome.rs`, `theme.rs`, `nodal/`
- `docs/studio-lite-ui.md`
- `docs/capturas/nueva-*.bmp` (saved, not opened)

### How the app is opened

Default studio (casual Blood design):

```bash
BLOOD=$HOME/.blood/toolchains/v0.0.23/blood cargo run -p liucast-app -- ui
# or, after build:
./target/debug/liucast ui
```

Also:

- `liucast ui --studio-lite` — previous workstation shell
- `liucast ui --headless [--mock] [--duration-ms N]`
- `liucast ui --workspace NAME` — named layout/PREVIEW draft
- F1 help, F2 login, F3 keys, F4 LUT, F5 record, F6 CUT, Esc close modal

Linux session at inventory time: `XDG_SESSION_TYPE=wayland`, `WAYLAND_DISPLAY=wayland-1`, `DISPLAY=:0`. The UI backend is **X11 only** (`libX11.so.6` via `dlopen`). That is XWayland on this host.

`liucast ui` was **not running** during this inventory. A debug binary exists at `target/debug/liucast` (mtime 2027-01-01 18:30). Do not kill a later live window unless it blocks reading.

### Blood pin

| Tree | Pin | Host toolchains |
|---|---|---|
| User `ui-nueva-casual` | **0.0.23** (`blood/workspace.blood`) | `~/.blood/toolchains/v0.0.23` and `v0.0.30` |
| Integration | **0.0.30** | same |

`PROGRESO.md` on the user tree: UI work was built with Blood 0.0.23; host default is 0.0.30. Rebuild agents on the user tree must keep `BLOOD=$HOME/.blood/toolchains/v0.0.23/blood` unless the coordinator rebases onto `integracion-blood` first.

Blood share of production code is still far below 50% (user `PROGRESO.md`: ~3.1%). Do not inflate lines to chase the quota.

Default window: 1280×720. Min 960×540. Max 3840×2160.

---

## 2. Engine function inventory

Legend:

- **present+wired** — control exists and reaches engine/core
- **present+disabled** — control exists, action refused with a reason
- **missing** — no current-UI control
- **fake-or-decorative** — drawn or clickable without a real engine effect, or engine event dropped

Two shells exist. **Current default UI** is the casual Blood studio (`liucast ui`). Studio Lite (`--studio-lite`) still holds many wired controls the casual UI dropped. Inventory lists **default first**, then Studio Lite when it differs.

### 2.1 Studio monitors and transitions

| Capability | Default casual UI | Studio Lite | Status |
|---|---|---|---|
| PREVIEW monitor | `blood/core/design.blood` live command kind 5 hit 0; blit in `crates/ui/src/native/design.rs` `render_live` → `draw_preview_monitor` | `nodal/mod.rs` `draw_viewers` / `draw_monitor` | **present+wired** (frame from snapshot; capture depends on host) |
| PROGRAM monitor | design.blood kind 5 hit 1 | same viewers, PROGRAM pane | **present+wired** |
| CUT | design.blood “Cortar” hit 1; F6; `blood_studio.rs` → `UiEvent::StudioCut` | top bar “Cortar”, F6 | **present+wired** when graph valid and not recording/streaming; otherwise hit 0 |
| FADE | design.blood “Fundido” hit 2; `StudioFade` | no Fade button found | **present+disabled**: `ui-core` sets `FADE NO DISPONIBLE: falta compositor de transicion real; usa CUT` |
| Fullscreen | none | none | **missing** |
| 100% view (monitor 1:1) | none | none | **missing**. Graph zoom 100% is a different control |
| PREVIEW inspect FINAL / WIDGET / NODO | missing on casual | `nodal/mod.rs` monitor buttons Final/Widget/Nodo → `StudioControl::Monitor` | casual **missing**; Lite **present+wired** |
| Guides | missing | “Guias” → `ToggleGuides` | casual **missing**; Lite **present+wired** |
| Dual / single viewer | missing | “Dual” / “Un visor”, Expandir/Contraer | casual **missing**; Lite **present+wired** |
| Canvas 16:9 / 9:16 (`1` / `2`) | missing on casual | Studio Lite keys `1`/`2` | casual **missing**; Lite **present+wired** |

Preview path: capture snapshot is capped at `PREVIEW_MAX_WIDTH/HEIGHT = 320` in `ui-core`, then nearest-neighbour scaled into the monitor (`mod.rs` `draw_preview_monitor`). That is engine+UI double scaling.

### 2.2 Scenes and sources

| Capability | Default casual UI | Studio Lite | Status |
|---|---|---|---|
| Select scene | design.blood scene rows hits 29–30; page `<` `>` hits 93/92; `SelectScene` | library tab Escenas + page ESCENAS | **present+wired** (casual shows 2 scenes per page) |
| Create scene | none | library `+` → `CreateScene` | casual **missing**; Lite **present+wired** |
| Rename scene | none | library `N` → `BeginRenameScene` | casual **missing**; Lite **present+wired** |
| Duplicate scene | none | library `D` → `DuplicateScene` | casual **missing**; Lite **present+wired** |
| Reorder scenes | none | none (`ReorderScene` not in ui-core) | **missing** |
| Hide source/layer | none | engine `LayerToggleVisible` exists; current Lite library does not show hide buttons | casual **missing**; Lite **missing** in current shell (engine wired in `main.rs`) |
| Lock source/layer | none | engine `LayerToggleLock` exists; no Lite control found | **missing** in UI |
| Reorder layers | none | engine `LayerUp`/`LayerDown`; no current Lite buttons found | **missing** in current UI |
| Select source/node from left list | design.blood Fuentes rows hits 10–15 → `SelectNode` | library Fuentes | **present+wired** |
| Add source | “Anadir fuente” / “Anadir” hit 31 → modal with 6 kinds | library tabs + search | casual **present+wired** for Pantalla/LUT/Texto/Mezcla/Salida; **Escala present+disabled** (`nodo ESCALA independiente no implementado`) |
| Move source on video | none. `UiEvent::MoveSource` is dropped in `main.rs` (`=> {}`) | none | **missing** in UI; leftover event is **fake-or-decorative** if ever emitted |
| Crop on video | none on casual | inspector crop rows on capture nodes (`CROP IZQ/DER/ARR/ABA`) | casual **missing**; Lite **present+wired** via inspector, not by dragging the picture |
| Resize source on video | none | inspector size rows for widgets | casual **missing**; Lite partial via inspector |

Casual empty/demo layout (non-live design ABI v2) still draws fake scenes “Estudio” / “Entrevista” and fake nodes. Live mode uses engine labels. Treat the v2 demo as **fake-or-decorative**.

### 2.3 Nodes

| Capability | Default casual UI | Studio Lite | Status |
|---|---|---|---|
| Show graph | design.blood “Nodos”; max 6 cards/page; Antes/Sigue hits 91/90 | Flow canvas | **present+wired** |
| Search / catalog | Tab or Anadir opens 6-item modal, not a search field | Biblioteca search, Tab, Ctrl+F, right-click opens search | casual **missing** real search; Lite **present+wired** |
| Connect | port hits 100–195 → Begin/CompleteLink | port click | **present+wired** |
| Disconnect | Alt/Shift+click on Lite ports; casual has no documented disconnect gesture | Lite **present+wired**; casual **missing** dedicated disconnect |
| Minimap | design.blood “Mapa” panel; click uses hit 28 (pan right). Dots are not a viewport | none | casual **fake-or-decorative** |
| Zoom | `+` `-` hits 25/26; keys `+` `-`; `SetGraphViewport` | wheel, `%` button resets 100% | **present+wired**. Casual zoom scales card width; cards stay on a 3-column grid (`node_x`/`node_y`), not free positions |
| Pan | `<` `>` hits 27/28; keys `h`/`l`. Pan Y forced to 0 in `blood_studio.rs` | middle-drag, wheel | casual pan **present+wired** but 1-axis and grid-based; Lite **present+wired** |
| Drag nodes | none | drag, marquee, Ctrl/Shift multi-select | casual **missing**; Lite **present+wired** |
| Groups | none | “Agrupar”, Ctrl+G, fold subgraph | casual **missing**; Lite **present+wired** (visual groups, not reusable macros) |
| Bypass | inspector “Saltar nodo” hit 68; key `b` | inspector Bypass row | **present+wired** |
| Undo / redo | Deshacer/Rehacer hits 66/67; Ctrl+Z/Y | top bar + shortcuts | **present+wired** when history flags set; otherwise hit 0 |
| Delete node | key Delete → action 82 | Supr | **present+wired** |
| Context menu | none | right-click opens node search, not a node context menu | casual **missing**; Lite **fake-or-decorative** as a context menu (it is search) |
| Snap grid | none | Snap/Libre | casual **missing**; Lite **present+wired** |

Casual node cards always print “Nodo listo”. That subtitle is **fake-or-decorative**.

### 2.4 Inspector, mixer, widgets

| Capability | Default casual UI | Studio Lite | Status |
|---|---|---|---|
| Inspector | right panel shows selected node **name only**; “Lo avanzado aparece al pedirlo.” | full `inspector.rows` with step/toggle/cycle/text/trigger | casual **fake-or-decorative** except LUT open + bypass; Lite **present+wired**, rows clip when panel is short (`break` if `row_y` exceeds panel) |
| Open LUT editor | “Abrir LUT” hit 22 when LUT node selected | inspector LUT fields + path | **present+wired** |
| LUT A/B compare | button drawn, hit 0 | inspector compare exists as param | casual **present+disabled** / decorative; engine returns `LUT: comparacion A/B no implementada` |
| Mixer VU | mic + master bars from `input[23]`/`[24]` | Audio page meters for MIC/SYS/OUT | casual **present+wired** for mic/master; system meter **missing** on casual. Demo mode draws empty tracks: **fake-or-decorative** |
| Mute | Micro/Master hits 80/81 | MIC/SYS/OUT mute | casual **present+wired** mic/master; system mute **missing**. Lite **present+wired** |
| Monitor / solo | none | Solo `S` on Audio page | casual **missing**; Lite **present+wired** |
| Gain | `+`/`-` mic 83/84, master 85/86 | gain buttons | **present+wired** |
| Mixer filters (gate, limiter, ducking) | none | inspector on audio nodes | casual **missing**; Lite **present+wired** when that node is selected |
| Lite mix strip under inspector | n/a | MIC/SYS/OUT + one `S` + `-` Master + `+` System | **fake-or-decorative / miswired**: solo is Mic only; `-` is Master; `+` is System |
| Lite inspector step track | n/a | track fill is always `track.2 / 2` | **fake-or-decorative** meter; `-`/`+` are real |
| Widget chat | none | library Widgets → `WidgetNodeKind::Chat` | casual **missing**; Lite **present+wired** as graph node |
| Widget alerts | none | Alert | casual **missing**; Lite **present+wired** |
| Widget donations | none | Donation | casual **missing**; Lite **present+wired** |
| Widget text | Anadir → Texto hit 73 | Text | **present+wired** |
| Widget image | none | Image | casual **missing**; Lite **present+wired** |
| Widget camera / metrics / stack / effect | none | library kinds | casual **missing**; Lite **present+wired** as nodes |
| Move/resize widget on canvas | none | inspector Pos/Size; old canvas drag not presented as DAG edit | casual **missing**; Lite partial |

### 2.5 Recording, destinations, login, settings

| Capability | Default casual UI | Studio Lite | Status |
|---|---|---|---|
| Recording | Grabar/Detener hit 3; F5 | Grabar / Detener; F5 | **present+wired** on Linux when PROGRAM has a live capture node; otherwise hit 0. Windows capture of the new studio is refused |
| Multi-destination | none | Salidas page: Twitch/YouTube toggle + Cfg | casual **missing**; Lite **present+wired** for module enable; real emit still gated |
| Stream keys | Claves hit 21 / F3; Twitch/YouTube/RTMP; masked field | not the casual keys modal | **present+wired** (local save, does not emit) |
| Login OAuth | Entrar hit 20 / F2; Twitch/YouTube; restore/renew/forget; public client IDs | OAuth requires the new UI | **present+wired** when public IDs exist; otherwise “Twitch/YouTube no listo” |
| EMITIR | Emitir hit 4 | EMITIR button → `UiEvent::Emit` | casual **present+disabled**: `EMITIR deshabilitado: falta validar puente audiovisual RTMPS exclusivamente local`. Lite button is wired, but `PROGRESO.md` still says emit stays disabled until local RTMPS A/V bridge |
| Encoders | add Salida MKV only | output node inspector Codec/Bitrate/FPS/IDR/Preflight; HEVC remains CONTRATO | casual **missing** encoder UI; Lite **present+wired** for H.264 params |
| Audio settings | mixer only | Audio page + inspector | casual partial; Lite **present+wired** |
| Video settings | none | inspector capture/filter rows | casual **missing**; Lite **present+wired** |
| Network settings | login + keys only | module Cfg modal | casual partial; Lite partial |
| Hardware | status line includes GPU via `telemetry_line` | no dedicated hardware page; Lite top bar does not show `telemetry_line` | casual **present+wired** as status text; dedicated hardware screen **missing** |
| Shortcuts | F1 help modal; listed keys in `interaction.rs` design mode | CLI banner + keys; no shortcuts screen | casual help **present+wired** as static text; editable shortcuts **missing** |
| Profiles / workspaces | Ctrl+S saves layout (action 94) | Guardar + `--workspace` | save **present+wired**; profile picker UI **missing** |
| Themes live editor | “Tema oscuro/claro” hit 40 toggles cream/charcoal | theme menu, 4 built-ins, `.lct` load, “Guardar tema” | casual **present+wired** toggle only. Lite switch+save **present+wired**. **Live token editor missing** in both |
| CSS-like theme files | none on casual | `~/.config/liucast/themes/*.lct` JSON | Lite **present+wired**; casual **missing** |
| Guided first use | modal state 4 on open: “1 Fuente 2 Preview 3 Cortar 4 Grabar” | `setup_open` exists in workspace; Lite shell does not show the casual wizard | casual **present+wired** as a static modal; Lite **missing** |
| Status line | bottom live text `labels[9]` + error `labels[8]` | top status word; no full telemetry bar in current `nodal/mod.rs` | casual **present+wired**; Lite status **partial** |
| Error log | errors land in `snapshot.status` / modal “No se pudo hacer” | status string | **missing** as a log viewer. Process logs go to `liucast-log`, not a UI panel |

### 2.6 Engine capabilities with no honest UI home yet

These exist in core/engine and must be reachable after rebuild, or marked disabled with a reason:

- Graph presets (`ApplyGraphPreset`)
- Node mute/solo (`ToggleNodeMute` / `ToggleNodeSolo`)
- Dual record 9:16 (CLI `record-live --dual-output`)
- Simulcast / RTMPS loopback (CLI / Lite modules)
- Output kinds: MKV, fMP4, Twitch, YouTube, TikTok, RTMP, RTMPS, SRT, WHIP
- Capture kinds: Wayland portal, PipeWire, DRM/KMS, synthetic, ALSA
- Filters: color dither/noise, audio mix, LUT, chroma, luma, transform, gain, gate, limiter, H.264, HEVC (contract), AAC
- Hardware probe string on `UiSnapshot.hardware_status`

---

## 3. Design system (implementable)

Intent: casual, striking, useful. Flat fills. No glow, no neon bloom, no scanlines, no CRT, no pixel-retro chrome, no drop shadows.

Studio Lite’s current gold/obsidian look and the casual cream/coral look are **inputs**, not the rebuild spec. Rebuild uses the tokens below.

### 3.1 Color tokens

Use 8-bit sRGB hex. One accent family. Semantic colors stay distinct from decoration.

**Light (default)**

| Token | Hex | Use |
|---|---|---|
| `bg` | `#F4EFE6` | window |
| `bg_raised` | `#FFF9F1` | panels |
| `bg_sunken` | `#E7DFD2` | wells, tracks |
| `card` | `#FFFFFF` | rows, nodes, dialogs |
| `ink` | `#1C1915` | primary text |
| `ink_muted` | `#5E574E` | secondary text |
| `line` | `#1C1915` | 2 px borders |
| `line_soft` | `#C9BBA8` | internal dividers |
| `accent` | `#1F4FD6` | selection, focus, primary |
| `accent_ink` | `#FFFFFF` | text on accent |
| `preview` | `#1F4FD6` | PREVIEW label/border |
| `program` | `#D63B2F` | PROGRAM / live |
| `record` | `#E24A32` | Grabar / Detener |
| `ok` | `#1F9D6A` | meters, success |
| `warn` | `#C48A12` | warnings |
| `danger` | `#C4332A` | errors, destructive |
| `cat_source` | `#E0B000` | sources |
| `cat_filter` | `#1F9D6A` | filters |
| `cat_widget` | `#C46B2C` | widgets |
| `cat_output` | `#D63B2F` | outputs |
| `video_bg` | `#111111` | monitor well |
| `disabled_fill` | `#E7DFD2` | disabled control |
| `disabled_ink` | `#8A8176` | disabled text |
| `overlay` | `#1C1915` at 40% | modal scrim, flat, no blur |

**Dark**

| Token | Hex |
|---|---|
| `bg` | `#1A1B1E` |
| `bg_raised` | `#24262B` |
| `bg_sunken` | `#121316` |
| `card` | `#2C2F36` |
| `ink` | `#F3EDE4` |
| `ink_muted` | `#B7AFA4` |
| `line` | `#F3EDE4` |
| `line_soft` | `#3A3E48` |
| `accent` | `#6B8CFF` |
| `accent_ink` | `#101218` |
| `preview` | `#6B8CFF` |
| `program` | `#FF6A5A` |
| `record` | `#FF6A5A` |
| `ok` | `#3DDC97` |
| `warn` | `#E0B000` |
| `danger` | `#FF6A5A` |
| `cat_source` | `#E0B000` |
| `cat_filter` | `#3DDC97` |
| `cat_widget` | `#E09A5A` |
| `cat_output` | `#FF6A5A` |
| `video_bg` | `#000000` |
| `disabled_fill` | `#2C2F36` |
| `disabled_ink` | `#7A756C` |
| `overlay` | `#000000` at 50% |

Hover = mix 8% ink into fill. Active = mix 16% ink into fill. Focus = 2 px `accent` ring outside the control, no glow.

### 3.2 Typography

FreeType comes later (render agent). Until then, keep a vector fallback, but **layout must use these sizes**, not the current 11–15 px Lite scale.

| Role | Size | Weight | Line |
|---|---|---|---|
| `display` | 22 | 700 | 28 |
| `title` | 16 | 700 | 22 |
| `body` | 14 | 500 | 20 |
| `label` | 13 | 600 | 18 |
| `meta` | 12 | 500 | 16 |
| `mono` | 12 | 500 | 16 |

Spanish labels keep accents once FreeType/UTF-8 land. Current casual ABI strips non-ASCII to `?` (`design.blood` `glyph`, `design.rs` ASCII filter). That is a rebuild blocker.

### 3.3 Spacing, controls, icons, radii, borders

Spacing scale (px): `2, 4, 8, 12, 16, 24, 32, 48`.

| Control | Height | Min width | Pad X |
|---|---|---|---|
| Button | 36 | 88 | 12 |
| Icon button | 36 | 36 | 0 |
| Compact icon button | 28 | 28 | 0 |
| Field | 36 | 160 | 10 |
| List row | 40 | panel | 12 |
| Tab | 32 | 72 | 10 |
| Toolbar | 48 | — | 12 |
| Status bar | 28 | — | 12 |
| Dialog | — | 480 | 20 |
| Node card | 88 | 160 | 10 |
| Port | 12 hit 20 | — | — |
| Meter | 8 | 80 | — |
| Slider track | 8 | 80 | — |
| Toggle | 36 × 56 | — | — |

Icon grid: 24×24 artboard, 2 px stroke, 20×20 live area, 2 px padding. Draw at 16 / 20 / 24 only.

Radii: panel 8, card/node 8, control 6, pill 18, monitor 4. No radius above 8 except pills.

Borders: 2 px `line` on panels and primary controls; 1 px `line_soft` inside lists. No double borders, no outer glow.

Hit target minimum: 32×32, preferred 36×36.

Scale: layout in logical px; render in physical px. Supported UI scale 100 / 125 / 150 / 175 / 200. Do not upscale a 1× framebuffer.

### 3.4 Components and states

Every interactive component implements: **normal, hover, active, focus, disabled, loading, error**.

| Component | Notes |
|---|---|
| `button` | primary / secondary / danger / ghost |
| `icon_button` | 24 grid icon, tooltip |
| `toggle` | on/off, not a fake SI/NO if a real switch fits |
| `slider` | real value fill, not a 50% dummy track |
| `stepper` | − value + |
| `meter` | VU, peak hold optional; muted = empty + label |
| `list_row` | leading icon, title, meta, trailing actions |
| `tab` | selected underline 2 px accent |
| `panel` | title + body + optional footer |
| `dialog` | scrim, title, body, actions; Esc closes |
| `toast` | status/error, 4 s, dismiss |
| `field` | text, password/masked, numeric |
| `menu` | theme, context, overflow |
| `node` | category bar, title, ports, bypass mark |
| `port` | video/audio/widget/control colors |
| `cable` | cubic, 2 px, selected 3 px |
| `monitor` | PREVIEW/PROGRAM, letterbox, 100% and fit |
| `splitter` | 8 px hit, 2 px line |
| `badge` | EN VIVO / EN ESPERA / GRABANDO |
| `empty` | empty list copy + primary action |
| `scrollbar` | if a list exceeds the panel |

Disabled: `disabled_fill` + `disabled_ink`, no hit. Loading: label changes (“Guardando…”) and hit off. Error: `danger` border + message, control stays usable unless the engine refuses.

---

## 4. File partition — exclusive ownership

Four worktrees. **No shared editable files.** If a file is listed for one agent, the others must not touch it. Coordinator-only files are listed last.

QA writes **reports only** under the QA worktree’s `qa/` folder (or the agent store). QA does not edit production sources.

### Coordinator pre-step (before agents start)

The current tree mixes concerns (`native/mod.rs`, `design.blood`, `design.rs`, `lib.rs`). Coordinator should land a **split commit or patch** that creates the empty/owned files below, then freeze coordinator-only paths. Until that split exists, agents still follow the lists: they may **create** their new files; they may not edit another owner’s files.

Suggested new files (create during coordinator split or by the owning agent on first edit):

- Render: `crates/ui/src/native/scale.rs`, `preview.rs`, `icons.rs`, `wayland.rs`, `freetype.rs`
- Components: `crates/ui/src/native/tokens.rs`, `components.rs`, `blood/core/tokens.blood`
- Screens: `crates/ui/src/native/screens.rs` (optional aggregator)
- QA: `qa/ui-walk.md` in the QA worktree only

### Agent 1 — Render and sharpness

Owns physical pixels, HiDPI, 100–200% scale, FreeType vector text, vector icons, native Wayland if XWayland blurs, preview without double scaling.

May edit only:

```
crates/ui/src/native/font.rs
crates/ui/src/native/x11.rs
crates/ui/src/native/win32.rs
crates/ui/src/native/wayland.rs          # new, optional
crates/ui/src/native/scale.rs            # new
crates/ui/src/native/preview.rs          # new
crates/ui/src/native/icons.rs            # new
crates/ui/src/native/freetype.rs         # new
crates/ui/src/native/nodal/paint.rs
```

Must not edit theme tokens, screen layout, `interaction.rs`, Blood design, or Cargo files. If FreeType / Wayland need `dlopen`, put the loader in the owned files above. Coordinator updates `crates/ui/Cargo.toml` only if a link flag is required; prefer `dlopen` like X11.

Contract with others: expose `scale_percent`, physical size, `draw_text`, `draw_icon`, `blit_preview_physical`. Screens consume those APIs; they do not rasterize.

### Agent 2 — Components and themes

Owns tokens, component chrome, theme files, live theme editor widgets.

May edit only:

```
crates/ui/src/native/theme.rs
crates/ui/src/native/tokens.rs           # new
crates/ui/src/native/components.rs       # new
crates/ui/src/native/chrome.rs
blood/core/theme.blood
blood/core/tokens.blood                  # new
```

Must not edit window backends, font raster, screen composition, or `blood_studio.rs`.

Live editor writes `.lct` (or a successor) through existing encoding JSON. Casual light/dark plus the four Lite themes must map onto section 3 tokens.

### Agent 3 — Screens and flows

Owns studio layout, dialogs, wiring of every inventory row to engine events, first-run, status/error surfaces.

May edit only:

```
blood/core/design.blood
crates/ui/src/native/design.rs
crates/ui/src/native/interaction.rs
crates/ui/src/native/screens.rs          # new, optional
crates/ui/src/native/nodal/mod.rs
crates/ui/src/native/nodal/layout.rs
crates/ui/src/native/nodal/graph.rs
crates/ui/src/native/nodal/inspector.rs
crates/app/src/blood_studio.rs
```

Must not edit font/backends/paint/theme/components. Must not change Blood ABI probes. New engine events go through coordinator (`lib.rs`, `ui-core`, `main.rs`).

Screens must restore Lite capabilities the casual UI dropped (scene CRUD, search, drag, groups, full inspector, widgets, mixer system channel, encoder rows) unless the coordinator marks a row deferred.

### Agent 4 — QA

Walk every control. Sizes from 1280×720 up. Long texts. Empty lists. Report to the module owner. Do not “fix” production files.

May edit only:

```
qa/ui-walk.md
qa/ui-walk-1280x720.md
qa/ui-issues.md
```

in the QA worktree. Optional: `docs/qa-ui/` if the coordinator later allows docs. **Not** `PROGRESO.md`, **not** `docs/capturas`.

QA records **probado / sin probar / pendiente**. Headless is not a substitute for a native window walk. Do not analyze capture bitmaps; use the live window or headless hitmaps/logs.

### Coordinator-only (nobody else edits)

```
Cargo.toml
Cargo.lock
crates/ui/Cargo.toml
crates/ui/src/lib.rs
crates/ui/src/native/mod.rs
crates/app/src/main.rs
crates/app/src/lut_editor.rs
crates/app/src/stream_keys.rs
crates/app/src/oauth_session.rs
crates/app/src/oauth_renewal.rs
crates/app/src/oauth_vigilance.rs
crates/ui-core/**
crates/blood/**
crates/graph/**
crates/video/**
blood/workspace.blood
blood/core/package.blood
blood/core/core.blood
blood/core/graph.blood
blood/core/studio.blood
blood/core/catalog.blood
blood/core/tools.blood
blood/core/config.blood          # integration tree
blood/core/nodes.blood
blood/core/presets.blood
blood/engine/**
blood/probe/**
blood/probe-win/**
.github/workflows/**
PROGRESO.md
docs/capturas/**
docs/blood-rust-boundary.md
docs/studio-lite-ui.md
docs/phase2-nodal-editor.md
```

`crates/ui/src/native/mod.rs` stays coordinator-only because it currently owns backend dispatch, hit types, preview blit, and telemetry. After the split, blit moves to agent 1’s `preview.rs`; hit enums can stay coordinator-owned.

`main.rs` stays coordinator-only: UI loop, OAuth, keys, LUT, recording.

If `crates/ui/Cargo.toml` must change for FreeType/Wayland, **only the coordinator** edits it.

### Overlap check

| Path | Owner |
|---|---|
| font, x11, win32, paint, scale, preview, icons, freetype, wayland | 1 |
| theme, tokens, components, chrome, theme.blood, tokens.blood | 2 |
| design.blood, design.rs, interaction, nodal except paint, blood_studio, screens.rs | 3 |
| qa/*.md | 4 |
| everything else listed above | coordinator |

---

## 5. Allowed deps

Already in use (C / OS):

- `libX11` (`dlopen libX11.so.6`)
- `libpipewire`
- `libva`
- `alsa-lib`
- `dbus`
- OS DLLs/APIs (Win32 GDI/user32, `dlopen`/`LoadLibrary`)

Newly allowed **if justified** for this rebuild:

- **FreeType** — vector text, HiDPI sharpness
- **libwayland-client** — native Wayland if XWayland blurs

Rules:

- C-only extra deps were authorized earlier
- **No new Rust crates**
- Prefer `dlopen` like X11
- Do not add GTK, Qt, SDL, GStreamer, or a Rust UI toolkit
- Coordinator records the justification in `PROGRESO.md` if FreeType or Wayland is actually linked

---

## 6. Current visual / code problems

From code and docs only. Capture BMPs were not opened.

### Cut-off and overlap

- Casual layout is absolute pixels in `design.blood`. At 1280×720, mixer, status, and “Mapa” share the bottom band (`bottom = height - 108`, mixer height 80, status at `height - 20`). Long status/error strings use `width - 800` starting at x=500 and will collide with Grabar/Emitir.
- Casual Fuentes rows stop when `row_y + 36 >= bottom - 52`; extra sources vanish with no scroll.
- Casual scenes show 2 per page; nodes 6 per page. No empty-state besides “Sin senal”.
- Casual inspector never lists parameters, so crop/encoder/widget fields are unreachable.
- Studio Lite inspector **drops rows** when `row_y + row_height > panel.bottom() - 30`.
- Studio Lite top bar **hides** Guardar/Deshacer/Rehacer when width is tight (`show_save/undo/redo`).
- Studio Lite library tabs are 3 columns × 2 rows in a 220–280 px panel; labels clip via `fit_label`.
- Modal width is fixed 500 or 560 px; at 960×540 they still fit, but login has 8 actions in 292 px height.

### Pixelation and scale

- Casual text commands use height 14; raster uses integer outline glyphs in `font.rs` with hard threshold. Accents become `?`.
- Studio Lite forces `physical.scale = 100` and ignores `workspace.scale_percent` even though Blood `studio.blood` still computes 100–150% logical size. Docs still mention a UI 100/125/150 button; current Lite chrome does not show it.
- X11/Win32 create a 1280×720 window and present 1:1. No DPI query (`GetDpiForWindow` absent). On this Wayland session the app is an X11 client, so compositor scaling can blur.
- Preview frames are stored at most 320×320, then nearest-neighbour stretched into the monitor. That is double scaling and blocky video.
- Casual monitor command draws black, then blits; tests only assert the well starts black.

### Fake, decorative, or incomplete

- Casual v2 demo: fake scenes, fake nodes, “Sin motor”, empty mixer labels.
- Casual “Nodo listo” on every live card.
- Casual minimap dots; click pans right.
- Casual inspector copy “Lo avanzado aparece al pedirlo” with no advanced panel.
- Casual add-node “Escala” disabled.
- LUT “Comparar A/B” drawn with hit 0.
- FADE always errors.
- EMITIR on casual always errors.
- `MoveSource` / `ResizeSource` / `SetSourceVisible` ignored in `main.rs`.
- Lite mix strip under inspector maps solo/gain to the wrong channels.
- Lite inspector step track always half-filled.
- Lite right-click is search, not a context menu.
- Lite theme menu switches/saves; it does not live-edit tokens.
- No fullscreen, no monitor 100% view, no error log panel, no hardware page, no shortcut editor, no profile picker.
- Guided first use is a four-step sentence, not a guided flow.
- Window title still says `MODO NODOS | RUIDO | TRAMA | MOCK` from the old chrome flags.
- `docs/phase2-nodal-editor.md` still describes Studio Lite as the shell `liucast ui` opens; `main.rs` now opens the casual studio by default.

### Incomplete screens vs engine

The casual studio is navigable and wires CUT, record, login, keys, LUT, add-node subset, connect, undo/redo, bypass, mixer mic/master, theme toggle, first-use modal. It is **not** a complete studio: scenes CRUD, source transform, full inspector, widgets beyond text, system audio, encoder/output settings, search, drag, groups, and settings pages are missing or only exist on `--studio-lite`.

Studio Lite is more complete and still incomplete: no fade, no fullscreen, clipped inspector, forced 100% raster, no native Wayland, no FreeType, HEVC contract-only, emit still gated in project status.

---

## Launch notes for the parent

1. Snapshot or commit the dirty user UI tree before creating worktrees. Do not push.
2. Decide Blood 0.0.23 (user tree) vs 0.0.30 (integration) **before** agents compile.
3. Run the coordinator file split so `mod.rs` / tokens / preview are not edited by two agents.
4. Launch four worktrees with the exclusive lists in section 4.
5. QA reports to owners; coordinator merges; coordinator updates `PROGRESO.md`.
6. Do not enable EMITIR or emit to real platforms.

End of coordinator prep.

---

## 6. Post-merge marks (`ui-integracion`)

Date: 2027-01-01. Worktree `/home/marcy/Desktop/liucast test/wt-ui-integracion`.
The historical tables above are the pre-rebuild baseline. Marks below are
the coordinator view after merging `ui-components`, `ui-render`,
`ui-screens` and `ui-qa`, plus coordinator wiring. **The UI is not approved.**

### Coordinator wiring

| Item | Mark |
|---|---|
| `mod tokens/components/scale/preview/icons/freetype/wayland` | done |
| `tokens.blood` rerun-if-changed | done |
| Wayland dispatch before X11 | done; native walk **probado** on this KDE host |
| FreeType coverage blend in `draw_text_ex` | done in code; pixel sharpness **sin probar** |
| Casual preview via `preview.rs` | done in code |
| `PREVIEW_MAX_*` 1920×1080 | done |
| `MoveSource` / `ResizeSource` / `SetSourceVisible` in `main.rs` | engine wired; casual widget chrome on monitors **present+wired** after hygiene |
| Spanish labels / Blood `glyph` | printable Unicode kept; live accent paint **sin probar** |
| dlopen FreeType / Wayland | kept; no new Rust crates |

### Casual inventory after rebuild

| Capability | Mark |
|---|---|
| PREVIEW / PROGRAM | **present+wired**; blit uses `preview.rs`; portal frame **sin probar** |
| CUT | **present+wired** |
| FADE | **present+disabled**: falta compositor de transicion real |
| Fullscreen | **present+disabled**: backend sin fullscreen |
| 100% monitor | **present+wired** (hits 47/48) |
| Scene create / rename / duplicate | **present+wired** (hits 32/33/34) |
| Reorder scenes | **present+disabled**: motor sin ReorderScene |
| Hide / lock layers | **present+wired** via layer hits |
| Search / catalog | Tab / Ctrl+F / Buscar hit 39 **present+wired**; Errores is hit 54 |
| Inspector rows | **present+wired** with scroll; LUT A/B **present+disabled** |
| Mixer system / solo / filters | **present+wired** |
| Widgets beyond text | **present+wired** via search |
| Settings pages | **present+wired** |
| EMITIR | **present+disabled**: falta puente RTMPS local |
| Theme toggle + `.lct` catalog | **present+wired**; live RGB token sliders **present+wired** on Ajustes → Tema |
| First use | **present+wired** as steps 1–4 |
| Empty lists | copy present: capas, búsqueda, errores |
| Move/resize source on video | **present+wired** widget chrome on PREVIEW/PROGRAM; live drag **sin probar** |
| Fuentes list | **present+wired** with scroll; rows use node titles |
| Escala node | **present+disabled** |
| Profile picker | **present+disabled**: usar `--workspace` |
| Shortcut remap | **present+disabled** |

### Studio Lite leftovers

| Item | Mark |
|---|---|
| Lite HiDPI | rasters 1:1 into the physical framebuffer, same path as casual; Blood geometry stays 100 because the buffer is already physical and 175/200 is outside the Lite ABI |
| Lite mix-strip / inspector clip / hit sizes | not re-walked this pass |

### Captures (saved, not opened)

- `docs/capturas/rebuild-inicio-1280x720.bmp`
- `docs/capturas/rebuild-estudio-1280x720.bmp`
- `docs/capturas/rebuild-ajustes-1280x720.bmp`
- `docs/capturas/rebuild-oscuro-1280x720.bmp`
- `docs/capturas/rebuild-estudio-disabled-1280x720.bmp`

