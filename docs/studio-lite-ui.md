# Studio Lite: módulos de UI y temas

Studio Lite rasteriza la estación de trabajo en software. El renderer consume
`UiSnapshot` y no toca captura, mezcla, codificación ni la ABI Blood del motor.

## Módulos

| Módulo | Responsabilidad |
|---|---|
| `native/mod.rs` | Contrato nativo, backend, raster de widgets ABI, blit de monitores de diseño |
| `native/chrome.rs` | Páginas, biblioteca, búsqueda y foco numérico de presentación |
| `native/interaction.rs` | Hit-testing, atajos y traducción de puntero/teclado a `UiEvent` |
| `native/font.rs` | Tipografía de contorno. El shim 5×7 queda solo para la ABI de widgets Blood |
| `native/theme.rs` | Tokens, registro, temas integrados y carga de temas propios |
| `native/nodal/layout.rs` | Geometría de áreas, recorte y rectángulos lógicos |
| `native/nodal/paint.rs` | Relleno, radios, bordes, texto, curvas Bézier |
| `native/nodal/graph.rs` | Tarjetas de nodo, puertos y cables |
| `native/nodal/inspector.rs` | Inspector contextual y modal de salida |
| `native/nodal/mod.rs` | Composición de la estación: barra, biblioteca, páginas, monitores |
| `native/x11.rs` / `native/win32.rs` | Ventana y eventos del sistema |

Los colores, radios y pesos visuales se leen de `ThemeTokens`. El selector de
tema está en la barra superior: el cambio es inmediato y la selección se
guarda en `studio-theme.txt`.

## Temas integrados

1. `obsidian-studio` — Obsidian Studio
2. `warm-graphite` — Warm Graphite
3. `mineral-sage` — Mineral Sage
4. `alabaster-light` — Alabaster Light

## Temas propios (`.lct`)

Ruta: `~/.config/liucast/themes/*.lct`, o `$XDG_CONFIG_HOME/liucast/themes`.
`LIUCAST_THEME_DIR` sustituye ese directorio (útil en pruebas). Cada archivo es
un objeto JSON canónico parseado por `liucast-encoding`, sin dependencias
externas.

```json
{
  "id": "studio-night",
  "name": "Studio Night",
  "background": "#141619",
  "panel": "#1c1f24",
  "card": "#262a31",
  "hover": "#2e333c",
  "border": "#323741",
  "text": "#e6e8ec",
  "muted": "#9aa0aa",
  "preview": "#3b82f6",
  "program": "#ef4444",
  "audio_ok": "#22c55e",
  "warning": "#c48a3a",
  "cat_input": "#5b7c99",
  "cat_effect": "#6d6578",
  "cat_color": "#a88a52",
  "cat_audio": "#6b8f71",
  "cat_output": "#a34d52",
  "port_video": "#7aa2c7",
  "port_audio": "#7dba86",
  "port_widget": "#8d8496",
  "port_control": "#9aa0aa",
  "radius_panel": 8,
  "radius_node": 7,
  "radius_control": 5,
  "space": 8,
  "stroke": 1
}
```

Colores: `"#rrggbb"` o entero `0xRRGGBB`. Radios de panel/nodo: 6–10. Radios de
control: 4–6. Si falta un campo o un valor es inválido, Studio Lite usa el
token de Obsidian Studio y muestra un aviso en la estación. Un archivo JSON
roto se omite con aviso y no detiene el renderer. **Guardar tema** escribe el
tema activo como `{id}.lct` en el directorio de temas.
