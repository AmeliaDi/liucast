# Fase 3: RTMP/RTMPS manual + grabación simultánea

> **Documento histórico.** Describe la implementación GStreamer archivada en
> `legacy/gstreamer-gtk`. Para el workspace portable actual, consultar
> [simulcast y recuperación](phase3-native-widgets.md#simulcast-y-pruebas-de-resiliencia).
> La grabación nativa y el simulcast RTMPS se probaron con receptores locales;
> eso no acredita emisión real a proveedores.

## Arquitectura

La grabación y la emisión comparten captura, codificación de vídeo y audio. Los
`tee` separan dos ramas:

- **MKV:** colas → `matroskamux` → `filesink`.
- **RTMP/RTMPS:** colas → `flvmux` → `rtmp2sink`.

Las colas de red tienen límite de tiempo y son `leaky=downstream`, para no
aplicar contrapresión a la grabación. El servidor y la clave se pasan por
separado a `rtmp2sink` (`location` y `stream`).

### Aislamiento de fallos

- Los errores del bus se clasifican por el elemento que los origina. Si son de
  la rama `stream-*`, la UI detiene solo esa rama.
- El EOS que un sink RTMP puede enviar hacia arriba se descarta en los pads del
  `tee`; de lo contrario podría contaminar el estado de audio/vídeo compartido.
- Al cerrar el MKV se acepta tanto el EOS del bus como el evento EOS sticky del
  `filesink`. En la práctica, un fallo RTMP puede impedir que el sink publique
  el mensaje de bus aunque el archivo sí haya recibido EOS.
- Al detener la grabación se desmonta primero la rama de red y después se
  finaliza el MKV.

## Clave de emisión

La clave se guarda en el llavero del sistema mediante `keyring` 3.6.3 con el
backend Secret Service:

- Servicio: `org.liucast.LiuCast`.
- Clave: `twitch-stream-key`.
- La UI la carga al arrancar y la guarda al pulsar «Guardar clave» o al iniciar
  la emisión.
- Si el llavero no está disponible, la emisión no se inicia.
- La clave no se escribe en JSON, logs ni archivos de configuración.

## Comandos

```sh
cd liucast

# Pruebas de unidad/integración
cargo test -p liucast-media --test recording -- --test-threads=1

# Prueba real contra el llavero del sistema (requiere sesión desbloqueada)
cargo test -p liucast-secrets -- --ignored --test-threads=1

# Streaming + grabación reales con un servidor RTMP local
cargo run -p liucast-media --example portal_stream_record -- \
  rtmp://127.0.0.1:1935/live test-key
```

## Validación realizada

- Fallo de red con `rtmp://127.0.0.1:1/live`: la emisión falla, la grabación
  sigue creciendo y el MKV finaliza correctamente.
- Cierre de grabación con una emisión activa: ambas ramas se desmontan y el MKV
  se finaliza.
- Llavero real KWallet/Secret Service: escritura, lectura y borrado de una
  clave de prueba.
- Servidor RTMP local con FFmpeg: emisión y MKV simultáneos.
- Camino completo con portal, VA-API, 1080p60 y RTMP local: MKV y FLV con
  vídeo H.264 y audio AAC verificados con `ffprobe`.

## Límites conocidos

- No se ha probado contra un ingest real de Twitch porque no hay una clave
  válida en el entorno.
- La reconexión automática tras perder la red no está implementada todavía;
  la rama de emisión se detiene limpiamente y la grabación continúa.
- La Fase 4 añadirá OAuth de Twitch/YouTube y la gestión de broadcasts.
- La prueba de resistencia de una hora sigue pendiente.