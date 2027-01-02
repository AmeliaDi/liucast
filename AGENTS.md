# LiuCast — reglas del proyecto

Estas reglas aplican a todo el trabajo en este repositorio.

## Código propio

- El código propio se escribe solo en **Rust**, **Blood** y **assembly**.
- Meta mínima: **50 % Blood** en el código de producción.
- No inflar líneas ni duplicar implementaciones para subir esa cuota.

## Dependencias

- Dependencias mínimas y justificadas.
- Las dependencias permitidas están en **C** o **Blood**.

## Plataformas

- Soportar **Windows** y **Linux**.
- Soportar **x64** y **ARM64**.

## Operación

- Sin `git push`.
- Sin borrar archivos del usuario.
- Sin abrir archivos `.ok`.
- Sin imprimir secretos.
- Sin emitir a plataformas reales.

## Pruebas y estado

- No relajar pruebas.
- Distinguir siempre: **probado**, **sin probar** y **pendiente**.

## Imágenes y avance

- No analizar imágenes.
- Registrar el avance en `PROGRESO.md`.
