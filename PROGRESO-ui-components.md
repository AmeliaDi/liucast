# UI components and themes

Rama: `ui-components`. Worktree: `wt-ui-components`. Fecha: 2027-01-01.

Agente 2. Solo archivos exclusivos: `theme.rs`, `tokens.rs`, `components.rs`, `chrome.rs`, `theme.blood`, `tokens.blood`. No se tocó `PROGRESO.md`, render, pantallas, ABI, `mod.rs` ni `package.blood`.

## Distinción de estado

| Pieza | Estado |
|---|---|
| Tokens claros/oscuros de la sección 3 | **probado** (`theme::tokens` + `blood test`) |
| Mix hover 8% / active 16%, foco 2 px, disabled/loading/error | **probado** |
| Componentes con los 7 estados y motivo de disabled | **probado** (comandos, sin raster) |
| Temas `.lct` JSON y CSS-like, editor en vivo | **probado** |
| Temas Lite mapeados a tokens de la sección 3 | **probado** (hot-swap nodal sigue pasando) |
| ABI Blood v11 `palette()` congelada | **probado** (`liucast-blood` `studio_theme`) |
| `cargo test -p liucast-ui --lib` | **probado** (56 ok, 3 ignored) |
| `blood test` / `blood check` en `blood/core` | **probado** (88 tests) |
| Cableado en `native/mod.rs` | **pendiente** (coordinador) |
| Pantalla del editor de tema | **pendiente** (agente 3) |
| Raster de `Cmd` en pantallas nuevas | **pendiente** (agentes 1 y 3) |
| ABI nueva para tokens casuales | **pendiente** (coordinador; v11 no puede cambiar) |
| Ventana nativa 1280×720 | **sin probar** |
| Windows / ARM64 | **sin probar** |

## Qué cambió

- `blood/core/tokens.blood`: números del sistema de diseño, mix, métricas y estados.
- `blood/core/theme.blood`: ABI v11 intacta; helpers `design_*` leen `liucast_tokens`.
- `crates/ui/src/native/tokens.rs`: mismos tokens en Rust (runtime hasta que exista ABI).
- `crates/ui/src/native/components.rs`: botón, icono, toggle, slider, stepper, medidor, fila, pestaña, panel, diálogo, toast, campo, menú, nodo, puerto, cable, monitor, splitter, badge, vacío, scrollbar y widgets del editor.
- `crates/ui/src/native/theme.rs`: Casual Light por defecto, Casual Dark, cuatro temas Lite mapeados, `.lct` JSON o CSS, ganchos del editor.
- `crates/ui/src/native/chrome.rs`: API Lite intacta; foco, loading, motivo de disabled, toast y editor.

Los componentes **no inventan** niveles de medidor, nombres ni estados de nodo. El llamador pasa valores reales. Un control disabled no recibe hit y puede devolver `reason`.

## API para pantallas (agente 3)

Hasta que el coordinador declare los módulos en `mod.rs`, Rust los compila así:

- `theme::tokens`
- `theme::components`
- `theme::*` (registro)
- `chrome::*`

### Tokens

```text
theme::design() -> DesignTokens          // borrador del editor si está abierto
theme::tokens::DesignTokens::light/dark
theme::tokens::Metrics::SPEC
theme::tokens::ControlState::{Normal,Hover,Active,Focus,Disabled,Loading,Error}
theme::tokens::TypeRole::{Display,Title,Body,Label,Meta,Mono}
theme::tokens::SPACE  // 2,4,8,12,16,24,32,48
```

Hover = 8% ink sobre el fill. Active = 16%. Foco = anillo `accent` de 2 px fuera del control. Sin glow.

### Temas

```text
theme::active() -> ThemeTokens     // campos Lite: background, panel, card, hover, border, text, muted, preview, program, audio_ok, warning, cat_*, port_*, radius_*, space, stroke
theme::catalog()
theme::select_index(i) / theme::select_id(id)
theme::toggle_casual()             // casual-light <-> casual-dark
theme::save_active()               // escribe ~/.config/liucast/themes/<id>.lct JSON
theme::warning() / menu_open / toggle_menu / close_menu
```

Ids: `casual-light` (defecto), `casual-dark`, `obsidian-studio`, `warm-graphite`, `mineral-sage`, `alabaster-light`.

`.lct` acepta JSON (claves nuevas `bg`,`ink`,… y alias Lite `background`,`text`,…) o CSS:

```text
id: paper
name: Paper
bg: #F4EFE6
accent: #1F4FD6
```

### Editor en vivo (la pantalla es del agente 3)

```text
theme::editor_tokens() -> &[&str]
theme::editor_begin()
theme::editor_get(name) -> Option<u32>
theme::editor_set(name, color) / editor_set_hex(name, "#RRGGBB")
theme::apply_draft()
theme::editor_cancel()
theme::editor_draft()

chrome::open_theme_editor()
chrome::close_theme_editor()
chrome::select_theme_token(name)
chrome::theme_editor_char(ch) / theme_editor_backspace()
chrome::commit_theme_token()
chrome::apply_theme_editor()
chrome::snapshot().theme_editor_open / theme_editor_token / theme_editor_hex
```

`theme::components::theme_editor(...)` emite la lista de tokens, muestras de color y el campo hex. No guarda sola: el agente 3 llama `save_active` o `apply_theme_editor`.

### Chrome de control

```text
chrome::set_pressed(bool)
chrome::set_focus(Option<&str>)
chrome::set_loading(id, Option<label>)     // None quita loading
chrome::loading_label(id)
chrome::set_disabled_reason(id, Option<reason>)
chrome::disabled_reason(id)
chrome::control_flags(id) -> (pressed, focused, loading, loading_label, reason)
chrome::show_toast(text, error) / dismiss_toast()
```

Toast: el agente 3 decide los 4 s; este módulo solo guarda el texto.

### Componentes

Todas las funciones interactivas reciben `ControlInput` (`id,x,y,w,h,hover,pressed,focused,disabled,loading,error,disabled_reason,error_message,loading_label`) y devuelven `ComponentOut { cmds, hit, reason, message }`.

```text
button(tokens, input, ButtonKind::{Primary,Secondary,Danger,Ghost}, label)
icon_button(tokens, input, icon, tooltip, compact)
toggle(tokens, input, on, label)
slider(tokens, input, value, min, max)     // fill = valor real
stepper(tokens, input, value_label)
meter(tokens, input, milli_0_1000, muted, label)  // muted = vacío + etiqueta
list_row(tokens, input, title, meta, selected)
tab(tokens, input, label, selected)
panel(tokens, x,y,w,h, title)
dialog(tokens, window_w, window_h, title, body)  // scrim plano
toast(tokens, window_w, window_h, text, error)
field(tokens, input, FieldKind::{Text,Password,Numeric}, value, placeholder)
menu(tokens, x,y,w, items, selected, hover)
node(tokens, input, title, NodeCategory, bypassed, selected)
port(tokens, input, PortKind)
cable(tokens, x0,y0,x1,y1, selected, kind)  // color/ancho; la cúbica la pinta el agente 1
monitor(tokens, x,y,w,h, program, label)
splitter(tokens, x,y,length, vertical, hover)
badge(tokens, x,y, BadgeKind::{Live,Standby,Recording})
empty(tokens, input, copy, action)
scrollbar(tokens, x,y,h, content_h, view_h, offset)  // vacío si no hace falta
```

`Cmd`: `Fill`, `Stroke`, `Text` (con `TypeRole`), `FocusRing`. El raster queda en render/pantallas.

Loading cambia la etiqueta (`Guardando…` si no hay `loading_label`) y apaga el hit. Error pinta borde `danger` y deja el control usable salvo que `disabled` venga del motor.

## Pedidos al coordinador

1. En `crates/ui/src/native/mod.rs` añadir `mod tokens;` y `mod components;` (hoy se incluyen con `#[path]` desde `theme.rs` para poder compilar). Tras el cableado se puede quitar el `#[path]`.
2. `crates/blood/build.rs`: `cargo:rerun-if-changed=../../blood/core/tokens.blood`.
3. No cambiar `palette()` v11 ni los asserts de `studio_theme()` hasta un ABI nuevo. `nodal::render` aborta si v11 deja de devolver `0x121418` / `0xe0a14a` / métricas 13/38/24.
4. Cuando se levante el freeze: nuevo request Blood para tokens casuales (claro/oscuro) y que `studio_theme()` deje de exigir la paleta Lite.
5. Agente 3: cablear pantallas a `theme::components` y al editor; no hardcodear hex.
6. Agente 1: rasterizar `Cmd` con FreeType en los tamaños `TypeRole` (22/16/14/13/12). El cable cúbico sigue en render.

## Blood

`tokens.blood` es dominio (paleta, mix, métricas, estados). Rust replica los mismos hex porque no hay ABI nueva. No se inflaron líneas.

## Compatibilidad

Studio Lite sigue leyendo `ThemeTokens`. Casual Light es el tema por defecto, así que el workstation Lite cambia de paleta al arrancar. Los tests nodales de hot-swap y scope siguen verdes.
