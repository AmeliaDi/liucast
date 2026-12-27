![LiuCast — Blood + Rust](docs/banner.svg)

![Blood 0.0.23 + Rust + ASM · Cero dependencias · Matriz 4/4 PASS · GPL-3.0](docs/badges.svg)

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

Binarios del release [v0.1.1](https://github.com/AmeliaDi/liucast/releases/tag/v0.1.1),
compilados desde este mismo repositorio. Cada artefacto se verifica con su
SHA-256 publicado en [`SHA256SUMS.txt`](https://github.com/AmeliaDi/liucast/releases/download/v0.1.1/SHA256SUMS.txt).

| Plataforma | Paquete | Notas |
|---|---|---|
| Linux x86_64 | [`liucast_0.1.1_amd64.deb`](https://github.com/AmeliaDi/liucast/releases/download/v0.1.1/liucast_0.1.1_amd64.deb) | glibc ≥ 2.34, runtime Blood real enlazado |
| Linux ARM64 | [`liucast_0.1.1_arm64.deb`](https://github.com/AmeliaDi/liucast/releases/download/v0.1.1/liucast_0.1.1_arm64.deb) | Binario estático musl con runtime Blood |
| Windows x86_64 | [`liucast_0.1.1_windows_x64.exe`](https://github.com/AmeliaDi/liucast/releases/download/v0.1.1/liucast_0.1.1_windows_x64.exe) | MSVC (cargo-xwin); DLL de Blood omitida en compilación cruzada |
| Windows ARM64 | [`liucast_0.1.1_windows_arm64.exe`](https://github.com/AmeliaDi/liucast/releases/download/v0.1.1/liucast_0.1.1_windows_arm64.exe) | MSVC (cargo-xwin); DLL de Blood omitida en compilación cruzada |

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
- **VA-API H.264 en Linux:** sesión real sobre `renderD*` AMD/amdgpu mediante
  carga dinámica de `libva`/`libva-drm`, superficies NV12, CBR, 30/60 FPS e
  intervalo de keyframes. `liucast vaapi-smoke` codifica 60–120 frames reales a
  MKV y valida avcC, NAL y bloques. En el host se probaron `1002:73ff` y
  `1002:1681`.
- **Captura real Linux:** vídeo de escritorio por `xdg-desktop-portal` ScreenCast
  + PipeWire (`WaylandPortal`), con PipeWire directo a un nodo explícito y
  respaldo DRM/KMS sobre framebuffer lineal 8-bit. Audio por ALSA (`S16_LE`)
  conectado al `AudioMixer` interno. `liucast record-live` graba 10 s reales a
  MKV con VA-API H.264 + PCM, sincroniza PTS/DTS en un timeline común y reporta
  latencia, CPU/GPU y `drop_reasons` de `liucast-stream`.
- **TLS 1.3 mínimo fail-closed:** X25519, AES-128-GCM, SHA-256/HKDF, X.509 con
  raíces del sistema Linux, hostname/SAN, vigencia, BasicConstraints/EKU y
  firmas P-256/RSA. RTMPS y OAuth de producción usan TLS sin degradar a texto
  plano; handshakes reales sin credenciales contra Twitch y Google pasan. En
  Windows las raíces del sistema aún no están implementadas: falla cerrado.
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

- **Encoders comprimidos:** VA-API H.264 es `Live` en Linux cuando abre una
  sesión real y pasa validación de NAL; no hay codificador H.264 software.
  Vulkan Video, V4L2/M2M, NVENC, AMF, QSV, Media Foundation y DXGI se detectan
  mediante APIs nativas cuando existen, pero sus sesiones de codificación no
  están implementadas y se reportan como `Detected` o `Unavailable`.
- **Captura nativa:** en Linux, `WaylandPortal`, `PipeWire`, `DrmKms` y `Alsa`
  son `Live` cuando el runtime y los permisos están presentes; `record-live`
  usó portal + PipeWire y ALSA reales en el host. V4L2, DXGI Desktop Duplication,
  WGC y WASAPI siguen siendo sondas `Detected` sin sesión. La importación
  DMA-BUF zero-copy y la conversión SIMD están marcadas con `TODO(opt-hw)` en
  captura y VA-API; hoy hay una copia CPU por frame y conversión escalar.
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
  revocación online y raíces de sistema no Linux; siempre falla cerrado. No se
  ha ejecutado un flujo OAuth completo con secretos reales.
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
  segura. No hay edición con puntero ni renderer completo de widgets todavía.
- **Hardware/plataformas/widgets:** `hw-probe` detecta hardware real y caché;
  un perfil solo pasa a `Verified` tras una sesión de encode real con sus
  parámetros y NAL válidos. Los perfiles fallidos o no ejecutables permanecen
  `ProbeFailed`/`Unverified`. No se ha validado una hora a 1080p60 ni deriva A/V.
  TikTok requiere acceso aprobado. Los widgets son funcionales en headless; el
  renderer visual nativo sigue pendiente.
- **Criterios de producto:** 1080p60 durante una hora, deriva A/V prolongada y
  pérdida de cuadros bajo carga sostenida no están verificados. La grabación real
  de escritorio se verificó 10 s en el host (2560x1440@30, portal/PipeWire +
  ALSA + VA-API + MKV), no en sesiones largas ni en otros compositores.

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
cargo run -p liucast-app -- preflight --platform twitch \
  --ingest rtmps://id.twitch.tv:443/app --width 1920 --height 1080 --fps 60 \
  --bitrate 6000 --keyframe-interval 120
cargo run -p liucast-app -- widget layout --output /tmp/liucast-layout.json
cargo run -p liucast-app -- widget mock --layout /tmp/liucast-layout.json
cargo run -p liucast-app -- replay test --output /tmp/liucast-replay.mkv
cargo run -p liucast-app -- self-test
cargo run -p liucast-app -- ui --headless --mock
cargo run -p liucast-app -- ui
cargo run -p liucast-app -- auth-url --provider twitch --client-id CLIENT_ID
```

Grabación sintética con selección explícita:

```sh
cargo run -p liucast-app -- record --synthetic \
  --output /tmp/liucast.mkv --container mkv \
  --video-codec raw --audio-codec pcm \
  --width 64 --height 36 --fps 10 --duration-ms 1000

# Encode H.264 real por VA-API y validación del MKV resultante
cargo run -p liucast-app -- vaapi-smoke \
  --output /tmp/liucast-vaapi-smoke.mkv --frames 60 --fps 30

# Grabación local real Linux de 10 s (portal/PipeWire + ALSA + VA-API + MKV)
cargo run --release -p liucast-app -- record-live \
  --output /tmp/liucast-live-10s.mkv --duration-ms 10000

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

Las pruebas de runtime solo se ejecutan en el host. En compilación cruzada se
omite la generación de Blood con el único flag `LIOCAST_BLOOD_SKIP_BUILD=1`; en
Linux se usa un stub Rust explícito y en Windows solo se compila el cargador
dinámico. La DLL de Blood no se enlaza en Windows hasta contar con enlace nativo
contra el callback del host; el ejecutable informa Blood no disponible. Consulta
`docs/blood-rust-boundary.md`.

`package` escribe en `dist/` (ignorado por Git) los cuatro artefactos de release
y `SHA256SUMS.txt` con metadatos fijos, gzip almacenado y ar/tar implementados en
Rust puro. El workflow `.github/workflows/release.yml` ejecuta `verify`, `matrix`
y `package` en tags `v*` y comprueba checksums además de exigir un checkout limpio.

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
- `crates/ui-core`: estado del estudio, snap 16:9/9:16, chrome conmutable, bus
  mock y módulos de plataforma/protocolo con estados explícitos.
- `crates/ui`: modelo/eventos UI, backend headless y ventanas nativas mínimas
  X11/Win32 con fallback seguro.
- `crates/app`: CLI.
- `crates/xtask`: verificación y matriz.
- `web/`: sitio promocional estático (Bun, sin dependencias; se publica en
  https://liucast.lol vía Vercel). Pruebas en `web/test` con `bun test`.
- `docs/`: notas históricas de fases, frontera Blood/Rust y `banner.svg`.
- `.github/workflows/release.yml`: verificación, matriz y empaquetado en tags
  `v*`.

## Restricción de stack

No se permiten dependencias externas ni wrappers/scripts en C, C++, Python o
JavaScript. Todo el código nuevo usa Blood, Rust o ensamblador. Los puntos
críticos están marcados con `// TODO(opt-hw):` para la fase de optimización.
