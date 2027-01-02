![LiuCast — Blood + Rust](docs/banner.svg)

![Blood 0.0.30 + Rust + ASM · Cero dependencias · Matriz 4/4 PASS · GPL-3.0](docs/badges.svg)

# LiuCast

Base portable de LiuCast para Linux y Windows, x86_64 y aarch64, escrita solo
en **Blood, Rust y ensamblador**. El workspace activo está en `liucast/` y no
has dependencias de terceros: únicamente crates internos mediante rutas y las
APIs del sistema operativo aisladas en módulos de plataforma. El prototipo
C/GStreamer/GTK es legado histórico y quedó fuera de este repositorio y del
workspace. El sitio promocional vive en `web/` y se publica en Vercel con
`vercel.json` (`outputDirectory: "web"`) en https://liucast.lol.

**Web:** https://liucast.lol · **Releases:** https://github.com/AmeliaDi/liucast/releases

## Descargas

Binarios del release [v0.2.0](https://github.com/AmeliaDi/liucast/releases/tag/v0.2.0),
compilados desde este mismo repositorio. Cada artefacto se verifica con su
SHA-256 publicado en [`SHA256SUMS.txt`](https://github.com/AmeliaDi/liucast/releases/download/v0.2.0/SHA256SUMS.txt).
Cambios por versión en [`CHANGELOG.md`](CHANGELOG.md).

| Plataforma | Paquete | Notas |
|---|---|---|
| Linux x86_64 | [`liucast_0.2.0_amd64.deb`](https://github.com/AmeliaDi/liucast/releases/download/v0.2.0/liucast_0.2.0_amd64.deb) | glibc ≥ 2.34, runtime Blood real enlazado |
| Linux ARM64 | [`liucast_0.2.0_arm64.deb`](https://github.com/AmeliaDi/liucast/releases/download/v0.2.0/liucast_0.2.0_arm64.deb) | Binario estático musl con runtime Blood |
| Windows x86_64 | [`liucast_0.2.0_windows_x64.exe`](https://github.com/AmeliaDi/liucast/releases/download/v0.2.0/liucast_0.2.0_windows_x64.exe) | MSVC (cargo-xwin); la DLL de Blood (`liucast_blood_probe.dll`, x64/ARM64) se compila y copia junto al `.exe` cuando hay librerías MSVC (cargo-xwin o `LIB`) |
| Windows ARM64 | [`liucast_0.2.0_windows_arm64.exe`](https://github.com/AmeliaDi/liucast/releases/download/v0.2.0/liucast_0.2.0_windows_arm64.exe) | MSVC (cargo-xwin); la DLL de Blood (`liucast_blood_probe.dll`, x64/ARM64) se compila y copia junto al `.exe` cuando hay librerías MSVC (cargo-xwin o `LIB`) |

## Rutas funcionales end-to-end

- **Codecs y bitstream:** generación de H.264 SPS/PPS/avcC, H.265 VPS/SPS/PPS/hvcC,
  AV1 sequence header/av1C, VP9 vpcC, AAC-LC ASC/ADTS, OpusHead/OpusTags y FLAC
  STREAMINFO. Conversión Annex-B ↔ length-prefixed y paquetes con PTS/DTS.
  **AAC-LC interno funcional (`liucast-codec`):** encoder propio `no_std` sin
  dependencias (44.1/48 kHz, mono/estéreo, CBR 16–320 kbps, ADTS + ASC) con
  fixtures bit-exactos en `crates/codec/fixtures/aac_*.adts.hex`. Limitaciones
  conocidas: un `global_gain`/factor de escala por canal, sin modelo
  psicoacústico, sin M/S y sólo bloques largos (el ruido blanco reconstruye con
  SNR bajo; el material tonal sale bien). **Opus** es sólo contrato
  (`OpusEncoderConfig`/TOC + `OpusHead`/`OpusTags`); no hay encoder CELT/SILK.
- **Contenedores:** MKV con H.264/H.265/AV1/VP9 + AAC/Opus/FLAC/PCM; FLV con
  H.264/AAC para RTMP; fMP4 fragmentado con init segment, `moof`/`mdat`,
  H.264/H.265/AV1/VP9 + AAC/Opus/FLAC/PCM. MKV y fMP4 escriben de forma
  incremental (flush por bloque/fragmento) y toleran cortes bruscos; los
  parsers internos aceptan archivos truncados.
- **Fuzzing de parsers:** `liucast-mkv`, `liucast-container` (fMP4),
  `liucast-rtmp` (AMF0, chunk, URL) y `liucast-net` (TLS 1.3: records,
  handshake, AES-GCM, DER, curvas, RSA, X.509) incluyen corpus deterministas de
  entradas malformadas en sus tests (LCG propio, sin `cargo-fuzz`).
  Correcciones asociadas: `trun` acotado por bytes restantes, profundidad AMF0
  máxima 32 y `chunk_size` máximo 16 MiB.
- **Software de referencia:** captura sintética RGBA/PCM, codificador software
  RAW/PCM + **AAC-LC real** (`AudioCodec::AacLc` codifica PCM S16_LE a frames
  ADTS), mezclador de audio y grabación a MKV/FLV/fMP4. La ruta RAW/PCM no
  comprime vídeo; el audio AAC-LC sí se comprime de verdad.
- **VA-API H.264 y H.265 en Linux:** sesión real sobre `renderD*` AMD/amdgpu
  mediante carga dinámica de `libva`/`libva-drm`, superficies NV12, CBR,
  30/60 FPS e intervalo de keyframes. `liucast vaapi-smoke --codec h264|hevc|av1`
  codifica 60–120 frames reales a MKV y valida avcC/hvcC, NAL y bloques; el
  HEVC emite VPS/SPS/PPS + IDR + TRAIL_R con RPS correcto y decodifica limpio en
  FFmpeg. AV1 se detecta en el render node pero sin entrypoint de encode en la
  AMD RX 6600M: `vaapi-smoke --codec av1` devuelve error honesto y no cae a
  H.264. En el host se probaron `1002:73ff` y `1002:1681` con H.264 y H.265.
  Tras un smoke correcto, `hw-probe` registra `smoke_verifications` y marca
  `Verified` solo ese códec+perfil.
- **Captura real Linux:** vídeo de escritorio por `xdg-desktop-portal` ScreenCast
  + PipeWire (`WaylandPortal`), con PipeWire directo a un nodo explícito y
  respaldo DRM/KMS sobre framebuffer lineal 8-bit. Audio por ALSA (`S16_LE`)
  conectado al `AudioMixer` interno. `liucast record-live` graba 10 s reales a
  MKV con VA-API H.264 + **AAC-LC por defecto** (`--audio-codec aac|pcm`,
  `--audio-bitrate` 16–320 kbps), sincroniza PTS/DTS en un timeline común y
  reporta latencia, CPU/GPU y `drop_reasons` de `liucast-stream`. Para pruebas
  sin portal/ALSA acepta `--video-source synthetic --audio-capture synthetic`
  (fuentes paced a 30 fps / 20 ms sobre reloj monotónico real).
- **Grabación dual 16:9 + 9:16:** `record-live --dual-output PATH` abre una
  segunda sesión VA-API H.264, compone cada frame al lienzo vertical con
  `Compositor`, lo convierte a NV12 y lo codifica en su propio `MultiStream` +
  `PacketRecorder` MKV. Ambas salidas tienen colas, métricas y validación A/V
  independientes (`av_first_offset_ms`, `av_last_offset_ms`, `av_drift_ms`).
  Reporta `rss_kb` y `vram_bytes` (start/peak/end), `elapsed_ms` y
  `fps_effective`. **Medido:** 5 min continuos 1280x720@30 + 720x1280@30 con
  0 drops, 0 resyncs y deriva A/V de -8 ms; a 1920x1080 + 1080x1920 el carril
  vertical cae a ~21.7 fps por coste CPU de composición.
- **TLS 1.3 mínimo fail-closed:** X25519, AES-128-GCM, SHA-256/HKDF, X.509 con
  raíces del sistema Linux (PEM) y de Windows (almacén `ROOT` vía `crypt32`
  nativo), hostname/SAN, vigencia, BasicConstraints/EKU y firmas P-256/RSA.
  RTMPS y OAuth de producción usan TLS sin degradar a texto plano; handshakes
  reales sin credenciales contra Twitch y Google pasan. En Windows las raíces
  del sistema ya se cargan desde `CertOpenStore(CERT_STORE_PROV_SYSTEM_W)`
  (compilado en la matriz; sin ejecución nativa Windows).
  Servidor Rust TLS de fixture en loopback: CA aislada, CertificateVerify y
  Finished verificados, eco cifrado de 22.000 bytes y rechazo de confianza,
  hostname, firma, Finished o tag AEAD incorrectos. Compartido por pruebas mediante
  la feature opt-in `liucast-net/test-support`, nunca habilitada por defecto;
  no modifica raices del sistema. Las identidades son publicas e inseguras,
  exclusivas de pruebas. El conector solo admite IP loopback y el puerto previsto.
- **Multistreaming:** salidas independientes con lienzos 16:9 y 9:16, FPS,
  bitrates, colas acotadas, descarte por salida, workers, reconexión con backoff
  y métricas. Una salida lenta no bloquea a las demás. El video RAW/sintético
  hacia destinos externos se bloquea por defecto; `--allow-synthetic` es solo
  una excepción explícita para pruebas con sinks falsos.
- **Preflight:** `liucast preflight --platform P --ingest rtmps://...` valida
  antes de emitir: GPU/encoder `Verified` mediante smoke real VA-API de 3
  frames, captura PipeWire/Wayland portal + ALSA `Live`, resolución/bitrate/IDR,
  handshake TLS 1.3 fail-closed contra el endpoint `rtmps://` y credencial en el
  llavero (`org.liucast.LiuCast`). Cualquier check fallido bloquea la emisión.
- **RTMP:** handshake simple v3 completo, connect/createStream/publish confirmados,
  ID asignado por el servidor, chunks AMF0 y FLV con timestamp AVC basado en DTS.
  Prueba TCP loopback recibe cabeceras H.264/AAC y paquetes de fixture, sin claves
  reales. No prueba decodificacion, captura/encoder ni ingesta de proveedor.
  El `RtmpsSink` real tambien entrega esas cabeceras y paquetes sobre TLS 1.3
  autenticado contra el servidor Rust local con CA aislada. CA no confiable y
  HTTP plano se rechazan antes de RTMP/clave; publish rechazado no envia medios.
  Ventanas ACK y PING se atienden durante las lecturas: el servidor TLS local
  espera ACK por cada 16 bytes de un mensaje incompleto antes de aceptar publish.
  Se prueban secuencias modulo 2^32, reset y rechazos de controles invalidos.
  EMITIR en Linux reenvía H.264/AAC del pipeline `record-live` por RTMPS.
  La prueba local autenticada recibe vídeo y audio de captura/encoder
  sintéticos. TLS de producción sigue fail-closed. Falta emisión a
  proveedores reales.
- **OAuth:** Authorization Code + PKCE S256, SHA-256 interno, `state`, receptor
  loopback y exchange/refresh por HTTP. Los tokens se guardan mediante
  `SecretStore` en el llavero del sistema.
- **Control:** perfiles, escenas, fuentes, salidas, selección de encoder,
  arranque/parada, inyección de paquetes y telemetría.
- **Hardware:** `hw-probe` enumera GPU por PCI, VRAM/enlace PCIe cuando sysfs
  los expone, backends con estado real, caché invalidable y recomendación
  separada de GPU de composición/encoding. Genera perfiles 16:9 y 9:16.
- **Plataformas:** asistente de validación para Twitch, YouTube, TikTok y
  RTMP/RTMPS, con credenciales en llavero y acciones requeridas explícitas.
- **Widgets:** layouts JSON por lienzo, snap a bordes/centros/grid/zonas
  seguras, drag/resize, bus de eventos con backpressure y modo mock offline.
- **Replay:** ring buffer acotado por tiempo/bytes, alineado a keyframes, con
  exportación de clips MKV/FLV/fMP4 mediante `PacketRecorder`.

## Contratos, detección y límites reales

- **Encoders comprimidos:** VA-API H.264 y H.265 son `Live` en Linux cuando
  abren una sesión real y pasan validación de NAL; no hay codificador H.264/H.265
  software. AV1 queda en contrato (sin encode entrypoint en el hardware probado).
  El codificador software `Live` cubre RAW RGBA, PCM S16_LE y **AAC-LC**
  (encoder interno), con `flush()` para el bloque parcial final. Opus/FLAC
  siguen siendo contrato/headers sin encoder. Vulkan Video, V4L2/M2M, NVENC,
  AMF, QSV, Media Foundation y DXGI se detectan
  mediante APIs nativas cuando existen, pero sus sesiones de codificación no
  están implementadas y se reportan como `Detected` o `Unavailable`.
- **Captura nativa:** en Linux, `WaylandPortal`, `PipeWire`, `DrmKms` y `Alsa`
  son `Live` cuando el runtime y los permisos están presentes; `record-live`
  usó portal + PipeWire y ALSA reales en el host. En Windows, `DxgiDesktopDuplication`
  (`dxgi.dll`+`d3d11.dll`, staging readback BGRA/RGBA) y `Wasapi`
  (`mmdevapi.dll`+`ole32.dll`, shared-mode PCM S16_LE con conversión
  `AUTOCONVERTPCM` y respaldo F32→S16; loopback si el dispositivo contiene
  `loopback`) son `Live` (compilados en la matriz cross x64/ARM64, sin
  ejecución nativa Windows). V4L2 y WGC siguen siendo sondas `Detected`/`Contrato`.
  La importación DMA-BUF/zero-copy y la conversión SIMD están marcadas con
  `TODO(opt-hw)` en captura y VA-API; hoy hay una copia CPU por frame y
  conversión escalar.
- **Transportes:** RTMPS usa TLS 1.3 fail-closed en Linux; `preflight` verifica
  el handshake real contra el endpoint `rtmps://` antes de emitir, pero no se
  validó un publish completo contra un ingest externo. SRT tiene codecs de
  paquetes y estructuras de handshake, pero no sesión caller/listener. WHIP
  tiene señalización HTTP/SDP y parsing de offer/answer, pero no ICE, DTLS ni
  SRTP.
- **Política RAW/sintético:** `OutputConfig::allow_synthetic` y
  `--allow-synthetic` están desactivados por defecto; `liucast-stream`,
  `StudioController`, `platform` y los sinks RTMP rechazan RAW/sintético hacia
  destinos externos. Las salidas locales `File`/MKV no se bloquean.
- **TLS:** el subconjunto mínimo acepta TLS 1.3, X25519 y AES-128-GCM-SHA256.
  Rechaza TLS 1.2, HelloRetryRequest, PSK/resumption, 0-RTT, grupos no X25519,
  revocación online y raíces de sistema fuera de Linux/Windows; siempre falla
  cerrado. No se ha ejecutado un flujo OAuth completo con secretos reales.
- **OAuth:** en Linux el exchange/refresh de producción usa
  `SystemOAuthClient` sobre TLS verificado y guarda tokens en el llavero;
  `auth-token` expone ese flujo. El contrato HTTP local sigue disponible para
  pruebas y solo admite loopback. TikTok se marca como dependiente de
  acceso/scopes aprobados; no se asume API pública.
- **UI:** `liucast-ui-core` concentra el estado del estudio, snap a zonas
  seguras 16:9/9:16, dithering/ruido conmutables, bus mock de widgets y
  módulos separados `twitch`/`youtube`/`tiktok`/`rtmp`/`srt` con estados
  `Live`/`Contract`/`Unavailable`. `liucast-ui` ofrece el modelo headless y
  ventanas nativas mínimas X11 (`dlopen libX11.so.6`) y Win32 (user32/gdi32)
  con render software retro 960x540; sin display cae a headless de forma
  segura. La ventana incluye pestañas `ESCENAS`/`CAPAS`/`AGREGAR` (CAPAS con
  orden Z, visibilidad `O` y bloqueo `L`), arrastrar y redimensionar widgets
  en el canvas con snap, previsualización `MOCK SI` (chat, alerta, donación,
  métricas, texto, imagen y cámara) y modal `CFG` (título del widget por
  teclado, tamaño, opacidad y zona segura; o ingest, formato 16:9/9:16 y
  bitrate de la salida). `GRABAR`/`DETENER` (F5) graba MKV local en un hilo
  aparte y `EMITIR` conecta las salidas `Live` activadas usando las claves del
  llavero (RTMP real; los cuadros de vídeo todavía no se reenvían desde la
  UI). Modo dual de vista (`RAPIDO`/`NODOS`, botones o `Tab`/`F6`): el modo
  rápido dibuja canvas 16:9/9:16 y capas, y el modo `NODOS` dibuja el grafo de
  `liucast-graph` (puertos tipados Video/Audio/Widget/Control, cables
  ortogonales, subgrafos plegables `[-]`/`[+]`, preset `PRESET 1 MIN`,
  arrastrar nodos y conectar puertos). Barra inferior dividida: mezclador
  `MIC`/`SISTEMA` con mute a la izquierda y telemetría real a la derecha
  (`CPU`/`GPU`/`ENC`/`FPS`/`DROPS`/`BITRATE`/salidas activas). Dithering Bayer
  4x4 en la pasada de trama y estado de hardware al abrir la ventana.
- **Chat de plataformas:** `liucast-platform` expone `twitch_chat` (IRCv3
  sobre WSS/TLS 1.3 `irc-ws.chat.twitch.tv:443` o IRC crudo `6697`; `PRIVMSG`
  → chat, `USERNOTICE` → alertas, `PING`/`PONG`, `RECONNECT` y
  `msg_channel_suspended`), `youtube_chat` (`liveChatMessages.list` con
  `Bearer`, `pollingIntervalMillis`, `nextPageToken`, `offlineAt` y backoff
  403/429/5xx) y `tiktok_bridge` (servidor loopback no oficial con secreto
  opcional). `liucast chat --platform twitch|youtube` imprime los eventos
  (`[CHAT]`/`[ALERTA]`/`[DONACION]`). La UI pinta los últimos eventos reales
  en los widgets `CHAT`/`ALERTA`/`DONAC`. Los protocolos se probaron contra
  servidores simulados; no hubo sesión autenticada real en tests.
- **Hardware/plataformas/widgets:** `hw-probe` detecta hardware real y caché;
  un perfil solo pasa a `Verified` tras una sesión de encode real con sus
  parámetros y NAL válidos. Los perfiles fallidos o no ejecutables permanecen
  `ProbeFailed`/`Unverified`. TikTok requiere acceso aprobado. Los widgets son
  funcionales en el renderer nativo y en headless.
- **Criterios de producto:** la grabación dual se verificó 5 min continuos
  (1280x720@30 + 720x1280@30, fuentes sintéticas) con 0 drops y deriva A/V de
  -8 ms; la grabación real de escritorio se verificó 10 s (2560x1440@30,
  portal/PipeWire + ALSA + VA-API + MKV). No se verificó 1 h ni 1080p60
  sostenidos en hardware real, ni otros compositores/hardware.

## Ejecutar

### Studio Lite y rediseño pendiente

`cargo run -p liucast-app -- ui` abre Studio Lite, el [editor nodal operativo](docs/phase2-nodal-editor.md).
El [DAG tipado y su integración con Blood](docs/phase1-dag-obs.md) y los
[widgets, simulcast y recuperación](docs/phase3-native-widgets.md) tienen sus
propias guías. La referencia a OBS no implica integrar `libobs` ni sus plugins.

**Pendiente: diseñar desde cero la interfaz definitiva.** No reutilizar la
estética de Studio Lite ni de la maqueta Blood: sin pixel art, tipografía
pixelada, scanlines ni ornamentos retro. Esta condición es visual; no elimina
el procesamiento de imagen, el dithering de vídeo ni los monitores. El objetivo
de 50 % de Blood en producción también sigue pendiente (2,963 % en el corte actual).

### Maqueta funcional independiente en Blood

`cargo run -p liucast-app -- ui --blood-design` abre la maqueta de integración,
no el rediseño definitivo. Su geometría, textos, catálogo de nodos, navegación
y estados locales se calculan en `blood/core/design.blood`; Rust rasteriza los
comandos y adapta la entrada X11/Win32.

PREVIEW y PROGRAMA usan buffers independientes del motor; editar PREVIEW no
cambia PROGRAM hasta CORTAR. La captura independiente corre en Linux cuando
existe una fuente real activa, sin requerir grabación. FUNDIDO y CORTAR durante
grabación siguen sin estar disponibles. Los seis nodos y dos escenas visibles
son páginas del modelo real, no ejemplos fijos; los puertos y cables corresponden
al grafo tipado. Clic en un puerto inicia el enlace y clic en otro lo completa.

Paneles ajustables mediante los tres divisores y guardados en el layout,
zoom/desplazamiento, inspector, mezclador MIC/MASTER y barra de estado.
Atajos: F1 asistente, F2 login, F3 stream keys, F4 LUT, Tab catálogo,
`+`/`-` zoom, `h`/`l` desplazamiento, `b` bypass, Supr borrar nodo,
Ctrl+Z/Y historial, Ctrl+S guardar y Esc cerrar. Brillo y scanlines solo
afectan al editor, nunca al vídeo. Los tamaños y clics se prueban sin analizar
imágenes; las capturas para revisión humana están en `docs/capturas/blood-*.bmp`.

**Integración parcial, no producto terminado:** selección/agregado/conexión de
nodos, bypass e historial llegan al motor; GRABAR/DETENER usan su worker local
Linux y muestran errores reales. Las pruebas de esta integración son offline,
no demuestran captura/grabación física desde la ventana nueva. MIC/MASTER
mute y ganancia llegan al mezclador existente; SISTEMA no tiene captura loopback.
F4 abre el editor del nodo LUT seleccionado: escribir la ruta no modifica el
grafo; Enter/APLICAR valida un `.cube` UTF-8 regular de hasta 16 MiB en un único
worker y aplica una entrada de historial a PREVIEW. Esc cancela la publicación
pendiente; QUITAR limpia la LUT. Intensidad, tetraedral, orden y espacios IN/OUT
se aplican inmediatamente a PREVIEW, no se revierten al cerrar el editor.
PROGRAM conserva sus parámetros hasta CORTAR. Se rechazan enlaces simbólicos
y rutas con `.ok`; errores de lectura/parseo aparecen en el editor. La validación
no congela el archivo: el pipeline lo vuelve a leer y puede fallar si cambia.
Comparación A/B sigue deshabilitada porque el pipeline no la implementa.
EMITIR queda bloqueado hasta conectar los paquetes reales de la UI al transporte
y probar polling seguro durante publicacion, reconexion y flujo local sostenido;
la ingesta RTMPS de fixtures y ACK/PING en negociacion ya pasan. Stream keys,
escala independiente y búsqueda textual siguen
sin conectarse: no hay logins simulados ni entrada de secretos. Sus controles
muestran `[--]` o explican la indisponibilidad al pulsarlos.

F2 abre LOGIN; CONFIGURAR CLIENT IDS PUBLICOS abre un formulario Blood, tambien
accesible desde el asistente F1. Clic/Tab selecciona campo, Backspace borra,
Enter aplica ambos IDs y Esc cancela sin cambiar los anteriores. Solo esta
sesion, sin guardar archivos ni iniciar login al aplicar; vaciar un campo
deshabilita ese proveedor, no revoca credenciales. No introducir client secrets,
tokens ni stream keys; el texto introducido no se registra en logs.
Tambien se puede iniciar con `--twitch-client-id ID_PUBLICO` /
`--youtube-client-id ID_PUBLICO` y `--blood-design`. El proveedor configurado usa navegador del sistema,
PKCE, retorno local, canje y validacion de identidad antes de guardar una unica
credencial del sistema. Esc descarta resultados pendientes; solo un intento
a la vez. Sin Client ID queda deshabilitado. La integracion se probo con
contratos locales, **no con cuentas, navegador ni llavero reales**. Renovacion
automatica/revocacion remota y obtencion OAuth de stream keys siguen pendientes; EMITIR bloqueado.
Las sesiones validadas de este proceso se revalidan cada 50 minutos
en el unico worker OAuth. `VALIDADA` indica una comprobacion reciente, no
permiso para emitir ni una cuenta simulada; desaparece al vencer la vigencia,
fallar o cancelar la revision. Caducidad monotonicamente acotada, sin extender
la vida del token al revalidar. No se restauran credenciales al iniciar.
Revisar no reescribe ni elimina el almacen; fallo exige reautorizar.
LOGIN ofrece BORRAR TWITCH/YOUTUBE LOCAL, incluso sin Client ID: abre una
confirmacion explicita que no consulta el almacen. Solo CONFIRMAR BORRADO LOCAL
elimina tokens OAuth actuales/legados del proveedor elegido en un worker,
sin tocar stream keys, archivos ni otro proveedor. Cancelar antes no borra;
despues de confirmar Esc no detiene la eliminacion. Un fallo parcial se informa
como incompleto y exige reintentar; no revive el estado VALIDADA. No revoca
la cuenta remota ni cierra el navegador. Probado solo con almacen en memoria.
RESTAURAR TWITCH/YOUTUBE requiere el Client ID publico configurado. Lee la
credencial conjunta o legada del proveedor en el worker y comprueba identidad
antes de mostrar VALIDADA; no abre navegador, no renueva ni reescribe tokens.
Ausencia, fallo o cancelacion conservan el almacen y no publican una sesion.
La lectura no ocurre automaticamente al iniciar. Twitch aporta TTL actual;
YouTube solo verifica canal propio, sin TTL ni prueba de origen del Client ID.
No se recicla una duracion guardada como si fuera una caducidad nueva.
RENOVAR TWITCH/YOUTUBE lee el refresh token local, solicita un grant y valida
el acceso nuevo antes de guardar una sola credencial y publicar VALIDADA.
Sin refresh pide OAUTH, sin bucles ni navegador automatico. Conserva el refresh
anterior solo si el grant no devuelve otro; una rotacion vacia se rechaza.
Google nativo solicita acceso offline sin ampliar scopes ni forzar consentimiento.
Esc descarta el resultado local, pero no deshace una posible rotacion remota:
cancelacion/fallo puede exigir OAUTH de nuevo. No toca stream keys ni el video.
La latencia del guardado nativo en el hilo UI, como en login, no se ha medido.
F3 / STREAM KEYS abre entrada manual enmascarada para Twitch, YouTube o RTMP
propio. Solo destino, longitud y estado de guardado llegan a Blood: nunca el
valor. Tab cambia destino y vacia el campo, Backspace edita, Enter guarda y
Esc descarta antes del guardado. ASCII sin espacios/control, maximo 4096 bytes.
GUARDAR reemplaza solo esa clave en `org.liucast.LiuCast`, en un worker fuera
del hilo UI. No lee claves existentes ni valida permisos. EMITIR usa esas
claves para el puente RTMPS local; no se ha emitido a un proveedor real.
Tras confirmar no se puede cancelar; error exige reintroducir y reintentar.
OBTENER OAUTH y PEGAR quedan deshabilitados con sus razones. Sin claves reales
ni llavero real en las pruebas. Detalles en la guia OAuth.
Registros, permisos y dependencia opcional C de escritorio (GLib `gio` >=2.50
en Linux; utilidad de sistema en Windows) en [OAuth de escritorio](docs/oauth-setup.md).

`cargo run -p liucast-app -- ui --blood-design --headless` solo renderiza el
snapshot del motor; no abre captura, grabación, red ni almacenes de secretos.
No admite `--mock`, que pertenece a la interfaz anterior. Las capturas antiguas
`blood-estudio-*` son de la maqueta aprobada; `blood-motor-1280x720.bmp` muestra
el nuevo snapshot del motor sin señal, guardado sin analizar imágenes.
`blood-lut-editor-1280x720.bmp` muestra el editor navegable con una ruta de
ejemplo, no una LUT cargada ni una sesión de captura física.
`blood-oauth-configurado-1280x720.bmp` muestra controles habilitados por flags
de configuracion de prueba, no una cuenta conectada ni un login simulado.
`blood-oauth-formulario-1280x720.bmp` muestra el formulario con IDs publicos
de fixture; guardado sin abrir ni analizar. Portapapeles y persistencia de IDs
todavia no estan implementados; las flags CLI siguen disponibles.
`blood-sesiones-contrato-1280x720.bmp` muestra los indicadores con fixtures
etiquetados CONTRATO LOCAL / NO ES CUENTA REAL, no un login de proveedor.

`cargo run -p xtask -- loc` mide líneas propias de producción Rust/Blood/Assembly
en `crates/` y `blood/`, excluyendo pruebas, manifiestos, generados, terceros y
enlaces simbólicos. Es un contador léxico reproducible, no una certificación
AST ni una afirmación de que se haya alcanzado el 50 % Blood.

```sh
cd liucast
cargo run -p liucast-app -- --help
cargo run -p liucast-app -- probe
cargo run -p liucast-app -- codecs
cargo run -p liucast-app -- encoders
cargo run -p liucast-app -- capture
cargo run -p liucast-app -- transports
cargo run -p liucast-app -- hw-probe --refresh --json
cargo run -p liucast-app -- hw-probe --apply
cargo run -p liucast-app -- platforms
cargo run -p liucast-app -- platform validate --platform twitch --stream-key KEY
cargo run -p liucast-app -- platform save-key --platform twitch --stream-key KEY
cargo run -p liucast-app -- preflight --platform twitch \
  --ingest rtmps://id.twitch.tv:443/app --width 1920 --height 1080 --fps 60 \
  --bitrate 6000 --keyframe-interval 120
cargo run -p liucast-app -- widget layout --output /tmp/liucast-layout.json
cargo run -p liucast-app -- widget mock --layout /tmp/liucast-layout.json
cargo run -p liucast-app -- replay test --output /tmp/liucast-replay.mkv
cargo run -p liucast-app -- self-test
cargo run -p liucast-app -- ui --headless --mock
cargo run -p liucast-app -- ui --headless --mock --duration-ms 60000
cargo run -p liucast-app -- ui
cargo run -p liucast-app -- auth-url --provider twitch --client-id CLIENT_ID

# Leer chat/alerta/donación en vivo de Twitch (IRC sobre WSS/TLS 1.3 o --raw-irc)
# Sin --token usa el token OAuth guardado en el llavero por `auth-token`
cargo run -p liucast-app -- chat --platform twitch --user BOT --channel CANAL
cargo run -p liucast-app -- chat --platform twitch --user BOT --channel CANAL --dry-run

# Leer chat/alerta/donación de YouTube (liveChatMessages.list + Bearer)
cargo run -p liucast-app -- chat --platform youtube --live-chat-id ID
# TikTok: sin API oficial pública; requiere aprobación y el puente local no oficial
cargo run -p liucast-app -- chat --platform tiktok

# Grabación sintética con AAC-LC real (MKV con pista A_AAC, verificado con ffprobe)
cargo run -p liucast-app -- record --synthetic \
  --output /tmp/liucast-aac.mkv --container mkv \
  --video-codec raw --audio-codec aac \
  --width 64 --height 36 --fps 10 --duration-ms 2000

# Grabación sintética con selección explícita (PCM passthrough)
cargo run -p liucast-app -- record --synthetic \
  --output /tmp/liucast.mkv --container mkv \
  --video-codec raw --audio-codec pcm \
  --width 64 --height 36 --fps 10 --duration-ms 1000

# Encode H.264 real por VA-API y validación del MKV resultante
cargo run -p liucast-app -- vaapi-smoke \
  --output /tmp/liucast-vaapi-smoke.mkv --frames 60 --fps 30

# Encode H.265 (HEVC) real por VA-API; marca h265/main Verified en hw-probe
cargo run -p liucast-app -- vaapi-smoke --codec hevc \
  --output /tmp/liucast-vaapi-hevc.mkv --frames 60 --fps 30

# AV1: devuelve error honesto si el render node no expone encode AV1
cargo run -p liucast-app -- vaapi-smoke --codec av1

# Grabación local real Linux de 10 s (portal/PipeWire + ALSA + VA-API + AAC-LC + MKV)
cargo run --release -p liucast-app -- record-live \
  --output /tmp/liucast-live-10s.mkv --duration-ms 10000 \
  --audio-codec aac --audio-bitrate 160000

# Grabación dual 16:9 + 9:16 (sintética, sin portal ni ALSA) y métricas de estabilidad
cargo run --release -p liucast-app -- record-live \
  --video-source synthetic --audio-capture synthetic \
  --width 1280 --height 720 --fps 30 --bitrate 4000 \
  --output /tmp/liucast-16x9.mkv \
  --dual-output /tmp/liucast-9x16.mkv --dual-width 720 --dual-height 1280 \
  --dual-bitrate 4000 --duration-ms 30000 --audio-codec aac

# Verificación del resultado
ffprobe -v error -show_entries stream=codec_name,width,height,r_frame_rate -of default=nw=1 /tmp/liucast-9x16.mkv

# Bucle de estabilidad de UI headless con eventos mock y muestreo de RSS
cargo run --release -p liucast-app -- ui --headless --mock --duration-ms 60000

# Intercambio OAuth de producción sobre TLS (guarda el token en el llavero)
cargo run -p liucast-app -- auth-token --provider twitch --client-id ID \
  --code CODE --verifier PKCE_VERIFIER
```

Si se selecciona `--video-codec h264` u otro códec comprimido sin un backend
nativo live, el comando falla de forma explícita; no genera un stream falso.

## Verificación

```sh
cd liucast
export PATH="$HOME/.blood/bin:$PATH"

cargo run -p xtask -- verify
cargo run -p xtask -- matrix
cargo run -p xtask -- package
cargo run -p xtask -- windows-dll --target x86_64-pc-windows-msvc
cargo test -p liucast-secrets -- --ignored -- --test-threads=1
```

`verify` ejecuta formato, clippy con `-D warnings`, todos los tests (incluida la
integración de reconexión con caída simulada, backoff, `DropOldest`/resync por
keyframe y MKV local), self-test MKV y los paquetes Blood. `matrix` ejecuta
`cargo check --workspace --all-targets`
y `cargo clippy -- -D warnings` para:

- `x86_64-unknown-linux-gnu`
- `aarch64-unknown-linux-gnu`
- `x86_64-pc-windows-msvc`
- `aarch64-pc-windows-msvc`

Las pruebas de runtime solo se ejecutan en el host. `xtask matrix` compila el
runtime Blood real en Linux x64/ARM64 y Windows x64/ARM64. El stub o el
cargador sin DLL solo aparecen si se pide `LIOCAST_BLOOD_SKIP_BUILD=1` o si
faltan las librerías MSVC. `cargo check -p liucast-blood --target *-windows-msvc`
compila la DLL real (`blood/probe-win`, export `liucast_blood_probe_pure`) usando
las librerías MSVC del caché de cargo-xwin (`LIB`) y la copia junto al ejecutable
en `target/<triple>/<profile>/liucast_blood_probe.dll`. Consulta
`docs/blood-rust-boundary.md`.

`package` escribe en `dist/` (ignorado por Git) los cuatro artefactos de release
y `SHA256SUMS.txt` con metadatos fijos, gzip almacenado y ar/tar implementados en
Rust puro. El workflow `.github/workflows/release.yml` ejecuta `verify`, `matrix`
y `package` en tags `v*`, comprueba checksums, exige un checkout limpio y crea o
actualiza el release de GitHub con los artefactos (`gh release`).

### Estabilidad prolongada y fuzzing (medido, host Linux x64)

Prueba de 5 min continuos con fuentes sintéticas en un `AMD Ryzen 9 6900HX` /
`Radeon RX 6600M` + `680M`, KDE Wayland, `--release`:

```sh
liucast record-live --video-source synthetic --audio-capture synthetic \
  --width 1280 --height 720 --fps 30 --bitrate 4000 \
  --output /tmp/16x9.mkv \
  --dual-output /tmp/9x16.mkv --dual-width 720 --dual-height 1280 \
  --dual-bitrate 4000 --duration-ms 300000 --audio-codec aac
liucast ui --headless --mock --duration-ms 300000
```

| Métrica | 16:9 | 9:16 |
|---|---:|---:|
| Duración | 300.025 s | 300.025 s |
| FPS efectivo | 30.00 | 30.00 |
| Paquetes vídeo / audio | 9002 / 14067 | 9002 / 14067 |
| Keyframes | 301 | 301 |
| `packets_dropped` / `resyncs` | 0 / 0 | 0 / 0 |
| Deriva A/V (`av_drift_ms`) | -8 ms | -8 ms |
| Tamaño MKV | 156 654 046 B | 156 654 046 B |

- RSS del proceso `record-live`: 65 960 kB inicio → 67 416 kB fin (pico 76 632 kB
  durante el arranque); VRAM: 1 370 816 512 B inicio → 1 352 462 336 B fin, pico
  1 387 728 896 B. Sin crecimiento sostenido.
- UI headless (`--mock`, 300 s): 5 976 eventos y 5 976 snapshots; RSS 48 652 kB
  inicio → 48 716 kB fin (+64 kB, sin fugas); `recent_events` acotado a 8.
- `ffprobe` confirma H.264 1280x720@30 + AAC 48 kHz estéreo y H.264 720x1280@30
  + AAC 48 kHz estéreo, 9002/14067 paquetes cada uno.
- Prueba de 15 s a 1920x1080 + 1080x1920: 131.6 % CPU máximo, `fps_effective`
  21.72 en ambos carriles (`capture_skipped=120`), 0 drops, deriva -25 ms. La
  composición vertical CPU es el cuello de botella; está marcada `TODO(opt-hw)`.
- Fuzzing: corpus deterministas en `liucast-mkv` (9 tests), `liucast-container`
  (15), `liucast-rtmp` (17) y `liucast-net` (62), incluidos todos en `verify`.

Estos datos son del host de desarrollo; no equivalen a 1 h de captura real de
escritorio ni a 1080p60 sostenido en todas las plataformas.

### DLL de Blood en Windows

`cargo run -p xtask -- windows-dll [--target x86_64-pc-windows-msvc |
aarch64-pc-windows-msvc] [--release] [--no-build]` compila
`liucast_blood_probe.dll` con `blood/probe-win` (export
`liucast_blood_probe_pure`) y valida con un parser PE interno que la máquina sea
`0x8664`/`0xAA64` y que estén las seis exportaciones requeridas
(`liucast_blood_probe_pure`, `blood_thread_enter/leave`,
`blood_last_trap_code/msg`, `blood_cdylib_last_trap`).

- **Desde Linux (cruzado):** necesita `cargo-xwin` y sus librerías MSVC en
  `~/.cache/cargo-xwin/xwin/...`; el comando los usa automáticamente y escribe
  `target/<triple>/<profile>/liucast_blood_probe.dll`.
- **En un host Windows nativo:** ejecuta el comando desde *Developer Command
  Prompt for VS* (o cualquier shell con `LIB` apuntando a las librerías
  `crt/lib`, `sdk/lib/um` y `sdk/lib/ucrt` de `<arch>`) para que `lld-link`
  resuelva `kernel32.lib`; `--target` es opcional y toma por defecto el triple
  del host. Si `LIB` no está definido y no hay caché de cargo-xwin, `build.rs`
  emite un warning y omite la DLL en lugar de romper la compilación.
- Copia `liucast_blood_probe.dll` junto a `liucast.exe` antes de distribuir; en
  runtime se busca en `LIOCAST_BLOOD_LIBRARY`, junto al `.exe` y en la ruta de
  compilación.

## Estructura

- `crates/core`: dominio y geometría portable, `no_std`.
- `crates/encoding`: binario/LEB128/Base64/URL/JSON internos.
- `crates/codec`: códecs, perfiles, bitstream, headers y paquetes PTS/DTS.
- `crates/encoder`: registro, negociación, fallback y backends software/nativos.
- `crates/capture`: captura sintética/nativa y mezclador de audio.
- `crates/container`: trait `Muxer`, FLV, fMP4 y adaptador MKV.
- `crates/mkv`: muxer/parser EBML/Matroska.
- `crates/stream`: multistreaming, doble lienzo, colas, reconexión y métricas.
- `crates/graph`: grafo DAG tipado (puertos Video/Audio/Widget/Control), preset
  `local-mkv-1min`, validación, subgrafos colapsables y JSON determinista.
- `crates/transport`: RTMP/RTMPS, SRT y WHIP.
- `crates/auth`: OAuth/PKCE, SHA-256, loopback y tokens en llavero.
- `crates/control`: perfiles, escenas, salidas, encoder y telemetría.
- `crates/hw-probe`: detección de GPU/PCI/VRAM, caché y perfiles recomendados.
- `crates/platform`: validación/planificación de Twitch, YouTube, TikTok y
  RTMP/RTMPS; credenciales en llavero.
- `crates/widget`: layouts, snap/drag/resize, bus de eventos y mock offline.
- `crates/replay`: ring buffer de paquetes y exportación de clips.
- `crates/media`: recorder sintético y grabación de paquetes MKV/FLV/fMP4.
- `crates/hal`, `crates/sys`: contratos y servicios de plataforma.
- `crates/secrets`: llavero del kernel Linux y Credential Manager.
- `crates/net`, `crates/rtmp`: transporte TCP y protocolo RTMP interno.
- `crates/blood`, `blood/probe`, `blood/core`: runtime/ABI y núcleo Blood.
- `crates/ui-core`: estado del estudio, snap 16:9/9:16, chrome conmutable, bus
  mock y módulos de plataforma/protocolo con estados explícitos.
- `crates/ui`: modelo/eventos UI, backend headless y ventanas nativas mínimas
  X11/Win32 con fallback seguro.
- `crates/app`: CLI.
- `crates/xtask`: verificación, matriz, empaquetado y `windows-dll`.
- `web/`: sitio promocional estático (Bun, sin dependencias; se publica en
  https://liucast.lol vía Vercel). Pruebas en `web/test` con `bun test`.
- `docs/`: `ARCHITECTURE_SPEC.md`, notas históricas de fases, frontera
  Blood/Rust, `banner.svg` y `badges.svg`.
- `CHANGELOG.md`, `HANDOFF_OPT.md`, `PROJECT_CONTEXT_AND_PROMPTS.md`,
  `BITACORA_PROMPTS_Y_CAMBIOS.md`: cambios por versión, handoff de optimización
  de hardware/`TODO(opt-hw)`, contexto del proyecto y bitácora de prompts.
- `.github/workflows/release.yml`: verificación, matriz y empaquetado en tags
  `v*`.

## Restricción de stack

No se permiten dependencias externas ni wrappers/scripts en C, C++, Python o
JavaScript. Todo el código nuevo usa Blood, Rust o ensamblador. Los puntos
críticos están marcados con `// TODO(opt-hw):` para la fase de optimización.
