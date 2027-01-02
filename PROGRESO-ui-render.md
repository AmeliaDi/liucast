# Progreso — agente 1 (render y nitidez)

Fecha: 2027-01-01. Worktree: `/home/marcy/Desktop/liucast test/wt-ui-render`. Rama: `ui-render`. Blood del árbol: **0.0.30**.

Sin push, sin `.ok`, sin secretos, sin emisión real, sin análisis de imágenes, sin tocar otros worktrees.

## Qué cambió

Archivos exclusivos de este agente:

- `crates/ui/src/native/font.rs` — FreeType si `libfreetype` carga; si no, contorno con cobertura antialias. Tamaños lógicos del spec (`meta 12`, `label 13`, `ctrl 14`, `head 16`). `draw_text` mezcla cobertura. El ABI 5×7 del widget Blood no escala.
- `crates/ui/src/native/freetype.rs` — `dlopen`/`LoadLibrary` de FreeType. Caras Noto/DejaVu/Segoe. Español con acentos en el raster.
- `crates/ui/src/native/scale.rs` — escala 100/125/150/175/200, DPI, tamaño físico.
- `crates/ui/src/native/preview.rs` — un solo blit físico: 1:1, caja al reducir, bilineal al ampliar, letterbox.
- `crates/ui/src/native/icons.rs` — iconos vectoriales 24×24, trazo 2 px, raster 16/20/24.
- `crates/ui/src/native/wayland.rs` — cliente Wayland nativo por `dlopen(libwayland-client.so.0)` + xdg-shell. Buffer físico y `set_buffer_scale`.
- `crates/ui/src/native/x11.rs` — consulta `Xft.dpi` / entorno, ventana y framebuffer en píxeles físicos. Aviso si hay `WAYLAND_DISPLAY`.
- `crates/ui/src/native/win32.rs` — Per-Monitor V2, `GetDpiForSystem`/`GetDpiForWindow`, ventana física, blit 1:1.
- `crates/ui/src/native/nodal/paint.rs` — texto con cobertura FreeType; blit de preview por `preview.rs`.

Cableado temporal: `native/mod.rs` es del coordinador, así que `font.rs` declara `scale`, `freetype`, `icons`, `preview` y `wayland` con `#[path]`. El crate **compila** sin editar archivos prohibidos.

## Contrato expuesto (cuando el coordinador cablee)

- `font::scale::percent`, `to_physical`, `physical_size`
- `font::draw_text`
- `font::icons::draw_icon`
- `font::preview::blit_preview_physical`

Las pantallas no rasterizan.

## Pedido de parche al coordinador

### `crates/ui/src/native/mod.rs`

```rust
mod font;
mod scale;
mod preview;
mod icons;
mod freetype;
#[cfg(target_os = "linux")]
mod wayland;
```

Luego quitar de `font.rs` los `#[path = "..."]` temporales.

En `NativeBackend::new` (Linux): si `font::wayland::WaylandBackend::available()`, abrir Wayland; si falla, X11.

Añadir `NativeBackendKind::Wayland` y el brazo en `poll_event` / `present` / `wants_redraw` / `kind`.

Sustituir `draw_preview_monitor` por `preview::blit_preview_physical` (el blit actual es nearest-neighbour).

En `draw_text_ex`, mezclar cobertura completa (`put_coverage(..., coverage)`) en lugar del umbral 128. Mientras tanto el estudio casual sigue umbralizando el texto FreeType.

`nodal/mod.rs` (agente 3 / coordinador) sigue forzando `physical.scale = 100`. Hay que respetar `workspace.scale_percent` y el DPI del backend.

`design.rs` (agente 3) sigue filtrando no-ASCII a error. El raster ya puede dibujar `áñ`.

`ui-core` `PREVIEW_MAX_* = 320` sigue capando el snapshot. Este agente no puede subirlo. El blit UI ya no hace un segundo nearest-neighbour.

### Dependencias

No hace falta cambiar `Cargo.toml` si se mantiene `dlopen`:

- Linux: `libfreetype.so.6` (texto vectorial HiDPI)
- Linux: `libwayland-client.so.0` (evitar el desenfoque de XWayland)
- Windows: `freetype.dll` opcional; si falta, queda el fallback de contorno
- Opcional más adelante: `libxkbcommon` para teclado Wayland con layout real. Hoy hay mapa evdev US.

No se piden crates Rust nuevos. No GTK/Qt/SDL.

### Blood

La matemática de escala está en `scale.rs` (Rust) porque este agente no puede crear `blood/core/*.blood`. Si el coordinador quiere layout Blood 0.0.30, puede envolver `to_physical` / snap 100–200.

## Estado de pruebas

**Probado**

- `BLOOD=$HOME/.blood/toolchains/v0.0.30/blood cargo test -p liucast-ui --offline --lib -- --test-threads=1`
- 52 passed, 0 failed, 3 ignored
- Incluye FreeType ASCII+`á`/`ñ`, iconos 24 y 48 px, preview 1:1 y letterbox, snap de escala, tests previos de diseño/nodos

**Sin probar**

- Ventana nativa Wayland en vivo (el backend aún no está en `NativeBackend::new`)
- Recorrido visual HiDPI 125–200 %
- Windows x64/ARM64 (GetDpi / freetype.dll)
- Teclado Wayland con layout español
- Nitidez del estudio casual: `draw_text_ex` sigue umbral 128 y `design.rs` sigue ASCII

**Pendiente (coordinador / otros agentes)**

- Cablear módulos y despacho Wayland
- Mezcla de cobertura en `mod.rs`
- Preview casual por `preview.rs`
- Subir o eliminar el tope 320 del snapshot
- Dejar de forzar escala 100 en Studio Lite

## Bloqueos

El crate compila. La ventana por defecto sigue siendo X11 hasta que el coordinador despache Wayland. En esta sesión (`XDG_SESSION_TYPE=wayland`, escala KDE 1, `Xft.dpi` 96) XWayland no debería ampliar; en un output a 150–200 % sí puede desenfocar.
