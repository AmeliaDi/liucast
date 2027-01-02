# LiuCast UI — Agent 3 (pantallas y flujos)

Fecha: 2027-01-01. Worktree: `wt-ui-screens`. Rama: `ui-screens`. Blood: **0.0.30**.
Sin push. Sin analisis de imagenes. Sin `PROGRESO.md` (solo coordinador).

## Estado

- **Probado:** `BLOOD=0.0.30 cargo test -p liucast-ui -p liucast-app`; `blood test core/design.blood` (8/8); `blood check core`.
- **Sin probar:** recorrido de ventana nativa 1280×720 / 1600×900; Windows; ARM64.
- **Pendiente:** cableado de coordinador listado abajo.

## Inventario actualizado (estudio casual por defecto)

| Capacidad | Marca | Notas |
|---|---|---|
| PREVIEW / PROGRAMA | present+wired | Frames del snapshot; 100% muestra el buffer de preview 1:1 |
| CUT | present+wired | Hit 1 / F6 |
| FADE | present+disabled | Hit 2 llega al motor; el motor responde `FADE NO DISPONIBLE` |
| Pantalla completa | present+disabled | Backend de ventana no expone fullscreen |
| Vista 100% | present+wired | Hits 47/48; el motor entrega preview reducido, no el fotograma nativo |
| Crear / renombrar / duplicar escena | present+wired | Hits 32/33/34 → Create/BeginRename/Duplicate |
| Reordenar escenas | present+disabled | El motor no expone ReorderScene |
| Ocultar / bloquear / subir capa | present+wired | Capas de widget → LayerToggleVisible/Lock/LayerUp |
| Mover fuente en el video | present+disabled | `MoveSource` se ignora en `main.rs` |
| Recorte | present+wired | Inspector CROP*; Recorte+ si el nodo tiene crop |
| Buscar / catalogo | present+wired | Buscar, Tab, Ctrl+F → TogglePalette |
| Conectar / bypass / undo / redo | present+wired | Igual que antes, mas menu contextual |
| Minimapa | present+wired | Lite: clic desplaza pan; casual: panel Mapa sigue en Blood |
| Zoom / grupos | present+wired | +/- ; Agrupar en menu si hay 2+ nodos |
| Menu contextual | present+wired | Clic derecho: buscar, agrupar, bypass, mute, desconectar, borrar |
| Inspector completo | present+wired | Filas reales con scroll; LUT A/B deshabilitado |
| Mezclador VU / mute / solo / sistema | present+wired | MIC, SISTEMA, MASTER |
| Filtros de mezcla | present+wired | Inspector del nodo de audio |
| Widgets chat/alertas/donaciones/texto/imagen | present+wired | Buscar → PaletteAdd |
| Grabacion | present+wired | Linux con captura en PROGRAMA |
| Multi-destino | present+wired | Ajustes → Destinos; EMITIR sigue bloqueado |
| Claves y login | present+wired | Modales existentes |
| Codificadores / audio / video / red / hardware | present+wired | Paginas de Ajustes con datos del snapshot |
| Atajos | present+wired | Lista; reasignacion deshabilitada |
| Perfiles | present+wired | Guardar; selector deshabilitado (`--workspace`) |
| Tema y `.lct` | present+wired | Catalogo + Guardar tema; editor de tokens en vivo pendiente de Agent 2 |
| Primer uso guiado | present+wired | Pasos 1–4 con Siguiente |
| Estado y registro de errores | present+wired | Barra + panel Errores |

Studio Lite (`--studio-lite`): inspector ya no tira filas sin reservar el mezclador; la tira MIC/SYS/OUT cablea mute, solo MIC y ganancia MASTER; Guardar/Deshacer/Rehacer no se ocultan; biblioteca de escenas tiene D/N; clic derecho abre menu contextual.

## Cableado vs deshabilitado

Cableado a eventos existentes: CreateScene, DuplicateScene, BeginRenameScene, TogglePalette, PaletteAdd, inspector NodeParam*, mixer sistema/solo, Layer*, ToggleNodeMute, DisconnectNode, GroupSelectedNodes, ApplyGraphPreset, ModuleToggle/Config, ThemeSelect/Save, SaveLayout, SelectCanvas.

Deshabilitado con motivo en espanol:

- FADE: falta compositor de transicion real
- EMITIR: falta puente RTMPS local
- Pantalla completa: backend sin fullscreen
- ReorderScene: no existe en ui-core
- MoveSource: `main.rs` lo descarta
- LUT A/B: no implementado
- Dual 9:16: solo CLI `record-live --dual-output`
- Atajos editables: el motor no guarda el mapa
- Editor de tokens: APIs de tema actuales cambian/guardan `.lct`, sin sliders
- Escala independiente: nodo no implementado
- Captura del estudio nuevo en Windows: no disponible

## Notas para el coordinador

1. Cablear `MoveSource` / `ResizeSource` / `SetSourceVisible` en `main.rs` si el arrastre en video debe ser real.
2. Anadir `ReorderScene` en ui-core si se pide reordenar escenas.
3. Agent 1: fullscreen y blit 100% fisico en `preview.rs`.
4. Agent 2: editor de tokens en vivo; esta rama llama `theme::catalog/select_index/save_active`.
5. `native/mod.rs` sigue siendo del coordinador; `screens.rs` se incluye desde `design.rs`.
6. No habilitar EMITIR ni emitir a plataformas reales.

## Commits

Ver `git log` de `ui-screens` tras esta pasada. Identidad: AmeliaDi `<AmeliaDi@users.noreply.github.com>`.
