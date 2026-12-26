# Fase 2: GPU y codificadores verificados

> **Documento histórico.** Describe la implementación GStreamer archivada en
> `legacy/gstreamer-gtk`. La detección de GPU portable existe, pero la
> codificación y verificación de NVENC/VA-API/x264 aún no están implementadas en
> el workspace portable.

## Detección

`EncoderProbe` combina dos fuentes de información:

- `/sys/class/drm/card*/device/{vendor,device,driver}` para identificar GPU y
  controlador.
- `gst::ElementFactory` para detectar `nvh264enc`, `vah264enc`,
  `vaapih264enc` y `x264enc`.

No se deduce que un codificador funciona por el modelo de GPU. Cada
codificador disponible se somete a una prueba real:

1. Generar 120 cuadros de 1920×1080 a 60 fps.
2. Codificar a H.264 y muxar en MKV.
3. Decodificar el archivo completo con `decodebin`.
4. Medir duración, bytes y errores.

La selección prioriza NVENC, después VA-API y finalmente x264, pero solo entre
codificadores que hayan superado la prueba.

## Caché

La UI llama a `EncoderProbe::run_with_cache()` y guarda el informe en
`~/.cache/liucast/encoders.json`.

La caché se invalida si cambia:

- La versión de GStreamer.
- La lista de GPU/controladores detectados.
- La resolución o fps de la prueba.
- La disponibilidad del codificador seleccionado.

Si no hay un codificador válido, no se escribe una caché de éxito.

## Integración con la grabadora

`RecordingConfig.encoder` contiene el codificador elegido. Si el codificador
hardware seleccionado falla al construir o arrancar el pipeline, `Recorder`
reintenta automáticamente con x264. La grabación solo se marca activa después
de que el pipeline alternativo alcance `Playing`.

## Comandos

```sh
cd liucast

# Informe completo con codificación real y decodificación
cargo run -p liucast-media --example encoder_probe

# Pruebas automatizadas
cargo test -p liucast-media --test encoder_probe -- --test-threads=1
cargo test -p liucast-media --test recording -- --test-threads=1
```

## Resultado en el equipo de desarrollo

- GPU: dos dispositivos AMD `1002:73ff` y `1002:1681`, driver `amdgpu`.
- `vah264enc`: **pasó** la prueba de codificación/decodificación.
- `x264enc`: **pasó** como respaldo.
- Selección: VA-API.
- Grabación real PipeWire de 3 segundos a **1920×1080, 60 fps**, H.264 + AAC,
  verificada con `ffprobe`.

NVENC no se pudo probar porque no hay hardware NVIDIA en este equipo. La
detección y el respaldo están implementados; falta validarlos en una máquina
NVIDIA. La prueba de resistencia de una hora sigue pendiente.