# LiuCast

Base portable de LiuCast para Linux y Windows, x86_64 y aarch64, escrita solo
en **Blood, Rust y ensamblador**. El workspace activo está en `liucast/` y no
tiene dependencias de terceros: únicamente crates internos mediante rutas y las
APIs del sistema operativo aisladas en módulos de plataforma. El prototipo
C/GStreamer/GTK se conserva en `legacy/`, fuera del workspace.

## Rutas funcionales end-to-end

- **Codecs y bitstream:** generación de H.264 SPS/PPS/avcC, H.265 VPS/SPS/PPS/hvcC,
  AV1 sequence header/av1C, VP9 vpcC, AAC-LC ASC/ADTS, OpusHead/OpusTags y FLAC
  STREAMINFO. Conversión Annex-B ↔ length-prefixed y paquetes con PTS/DTS.
- **Contenedores:** MKV con H.264/H.265/AV1/VP9 + AAC/Opus/FLAC/PCM; FLV con
  H.264/AAC para RTMP; fMP4 fragmentado con init segment, `moof`/`mdat`,
  H.264/H.265/AV1/VP9 + AAC/Opus/FLAC/PCM.
- **Software de referencia:** captura sintética RGBA/PCM, codificador software
  RAW/PCM, mezclador de audio y grabación a MKV. Es una ruta real y verificable,
  pero no comprime vídeo ni audio.
- **Multistreaming:** salidas independientes con lienzos 16:9 y 9:16, FPS,
  bitrates, colas acotadas, descarte por salida, workers, reconexión con backoff
  y métricas. Una salida lenta no bloquea a las demás.
- **RTMP:** handshake, connect/publish, chunks AMF0, FLV packetization y sink
  integrable con el motor multistream. No se ha validado contra un ingest real.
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

- **Encoders comprimidos:** no hay codificador H.264/H.265/AV1/VP9 software
  implementado. VA-API, Vulkan Video, V4L2/M2M, NVENC, AMF, QSV, Media
  Foundation y DXGI se detectan mediante APIs nativas cuando existen, pero sus
  sesiones de codificación no están implementadas. Se reportan como `Detected`
  o `Unavailable`, nunca como `Live`.
- **Captura nativa:** PipeWire, xdg-desktop-portal/Wayland, DRM/KMS, V4L2,
  DXGI Desktop Duplication, WGC, ALSA y WASAPI tienen backend y sonda de
  runtime. La captura real y zero-copy está pendiente. La fuente sintética es la
  única captura `Live` actual.
- **Transportes:** RTMPS no tiene TLS y devuelve `TlsUnavailable`. SRT tiene
  codecs de paquetes y estructuras de handshake, pero no sesión caller/listener.
  WHIP tiene señalización HTTP/SDP y parsing de offer/answer, pero no ICE,
  DTLS ni SRTP. RTMP/RTMPS no se validaron contra un ingest externo.
- **OAuth:** el intercambio por HTTPS de producción requiere TLS, por lo que el
  flujo real contra Twitch/YouTube/TikTok no puede completarse todavía. El
  contrato HTTP local y el almacenamiento de tokens sí están probados. TikTok
  se marca como dependiente de acceso/scopes aprobados; no se asume API pública.
- **UI:** modelo, eventos y backend headless. No hay ventana nativa ni
  persistencia de layout.
- **Hardware/plataformas/widgets:** `hw-probe` detecta hardware real y caché,
  pero los perfiles siguen `Unverified` hasta una prueba de encoder real.
  TikTok requiere acceso aprobado. Los widgets son funcionales en headless;
  el renderer visual nativo sigue pendiente.
- **Criterios de producto:** 1080p60 durante una hora, deriva A/V, pérdida de
  cuadros, tolerancia a fallos de red/widgets y grabación real de escritorio no
  están verificados.

## Ejecutar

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
cargo run -p liucast-app -- widget layout --output /tmp/liucast-layout.json
cargo run -p liucast-app -- widget mock --layout /tmp/liucast-layout.json
cargo run -p liucast-app -- replay test --output /tmp/liucast-replay.mkv
cargo run -p liucast-app -- self-test
cargo run -p liucast-app -- auth-url --provider twitch --client-id CLIENT_ID
```

Grabación sintética con selección explícita:

```sh
cargo run -p liucast-app -- record --synthetic \
  --output /tmp/liucast.mkv --container mkv \
  --video-codec raw --audio-codec pcm \
  --width 64 --height 36 --fps 10 --duration-ms 1000
```

Si se selecciona `--video-codec h264` u otro códec comprimido sin un backend
nativo live, el comando falla de forma explícita; no genera un stream falso.

## Verificación

```sh
cd liucast
export PATH="$HOME/.blood/bin:$PATH"

cargo run -p xtask -- verify
cargo run -p xtask -- matrix
cargo test -p liucast-secrets -- --ignored -- --test-threads=1
```

`verify` ejecuta formato, clippy con `-D warnings`, todos los tests, self-test
MKV y los paquetes Blood. `matrix` ejecuta `cargo check --workspace --all-targets`
y `cargo clippy -- -D warnings` para:

- `x86_64-unknown-linux-gnu`
- `aarch64-unknown-linux-gnu`
- `x86_64-pc-windows-msvc`
- `aarch64-pc-windows-msvc`

Las pruebas de runtime solo se ejecutan en el host. En compilación cruzada se
omite la generación de Blood por falta de sysroots/linker; en Windows se
compila el cargador dinámico real. Consulta `../HANDOFF_OPT.md` para la matriz
exacta, el estado funcional de cada backend y las optimizaciones pendientes.

## Estructura

- `crates/core`: dominio y geometría portable, `no_std`.
- `crates/encoding`: binario/LEB128/Base64/URL/JSON internos.
- `crates/codec`: códecs, perfiles, bitstream, headers y paquetes PTS/DTS.
- `crates/encoder`: registro, negociación, fallback y backends software/nativos.
- `crates/capture`: captura sintética/nativa y mezclador de audio.
- `crates/container`: trait `Muxer`, FLV, fMP4 y adaptador MKV.
- `crates/mkv`: muxer/parser EBML/Matroska.
- `crates/stream`: multistreaming, doble lienzo, colas, reconexión y métricas.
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
- `crates/ui`: modelo/eventos UI y backend headless.
- `crates/app`: CLI.
- `crates/xtask`: verificación y matriz.

## Restricción de stack

No se permiten dependencias externas ni wrappers/scripts en C, C++, Python o
JavaScript. Todo el código nuevo usa Blood, Rust o ensamblador. Los puntos
críticos están marcados con `// TODO(opt-hw):` para la fase de optimización.
