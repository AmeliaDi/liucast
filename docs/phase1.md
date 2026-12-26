# Fase 1: captura y grabación MKV

> **Documento histórico.** Describe la implementación GStreamer/GTK archivada en
> `legacy/gstreamer-gtk`. El workspace portable actual solo genera MKV con
> cuadros sintéticos; consulta el README de `liucast/`.

## Flujo actual

1. `PipeWireStream::request()` crea una sesión `ScreenCast` con
   xdg-desktop-portal, pide un monitor y obtiene el descriptor y el nodo
   PipeWire.
2. `Recorder::start(RecordingSource::PipeWire(stream))` construye el pipeline,
   espera a que alcance `Playing` y solo entonces marca la grabación como activa.
3. El vídeo se escala a 1920×1080 a 60 fps y se codifica con x264.
4. El audio de escritorio (`@DEFAULT_MONITOR@`) y el micrófono por defecto se
   normalizan a 48 kHz estéreo, se mezclan y se codifican como AAC.
5. Las ramas de audio/vídeo pasan por colas y convergen en `matroskamux`.
6. Al detener, se envía EOS, se espera el cierre del muxer y se comprueba que el
   archivo no esté vacío. La UI hace esta espera en un hilo para no bloquear GTK.

## Errores visibles

- El estado `Playing` se confirma antes de mostrar «Grabando».
- Los mensajes `Error` y `Eos` del bus se consultan periódicamente.
- La UI muestra bytes escritos y errores del motor.
- Una ruta no escribible devuelve error y no deja una grabadora activa.
- Cerrar la ventana mientras se graba intenta finalizar el MKV.

## Verificaciones realizadas

- Prueba sintética H.264/AAC con `ffprobe`.
- Prueba sintética 1920×1080 a 60 fps.
- Prueba de estado: doble inicio y stop sin inicio.
- Prueba de error de escritura en `/proc`.
- Captura real de 3 segundos por portal/PipeWire, con MKV de 2560×1440 y AAC
  verificado mediante `ffprobe`.
- Arranque de la aplicación GTK4/libadwaita en la sesión gráfica.

## Límites conocidos

- Todavía no se ha ejecutado la prueba de resistencia de una hora ni la
  medición de deriva A/V. No se debe dar por cumplido ese criterio aún.
- El codificador actual es x264 por CPU; NVENC/VA-API pertenecen a la Fase 2.
- No hay selección de micrófono/salida en la UI; se usan los dispositivos por
  defecto.
- La sesión del portal no se restaura con token; puede pedirse de nuevo tras
  cerrar una grabación.
- Blood sigue presente en la sonda y en el núcleo experimental, pero no se
  invoca desde el hilo multimedia.