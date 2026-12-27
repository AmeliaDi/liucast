# LiuCast — sitio web

Página promocional estática de LiuCast (1985–1998: biseles duros, mapa de bits,
tramado y ruido con interruptor visible). Se sirve con **Bun** sin dependencias
externas.

## Desarrollo local

```sh
cd web
bun run dev     # http://127.0.0.1:4173
bun test        # pruebas del motor de widgets e integridad del sitio
```

Archivos:

- `index.html`: estructura y contenido.
- `styles.css`: sistema visual, biseles, patrones de tramado y responsive.
- `layout.js`: motor puro de snap/drag/resize por escena y aspecto (probado con Bun).
- `app.js`: interacción (ruido ON/OFF, menú, plataformas, copia y banco de widgets).
- `serve.js`: servidor estático mínimo con Bun.
- `og-image.png`: banner 1280x400 para Open Graph/Twitter (generado desde `docs/banner.svg`).
- `fonts/`: Press Start 2P y VT323 con licencias OFL.
- `test/`: pruebas `bun test`.

## Despliegue en Vercel

El repositorio `AmeliaDi/liucast` incluye `vercel.json` en la raíz con
`outputDirectory: "web"`. Importa el repositorio en Vercel con:

- Framework Preset: **Other**
- Build Command: (vacío)
- Output Directory: `web`
- Install Command: (vacío)

También puedes importar solo la carpeta `web/` como *Root Directory*.

## Reglas estéticas

- Sin bordes redondeados, sin vidrio, sin blur y sin degradados morados.
- El interruptor **TRAMA/RUIDO: ON/OFF** de la barra superior activa/desactiva
  el tramado del fondo y la capa de ruido.
