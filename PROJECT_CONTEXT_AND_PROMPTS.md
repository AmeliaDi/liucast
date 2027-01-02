# LiuCast — contexto real, verificación y prompts de continuidad

**Estado vigente (2027-01-01):** consultar [avance y pendientes](PROGRESO.md#estado-actual-y-siguientes-pasos).
Corte mínimo sano: `liucast/` en `hygiene/blood-030-conflicts`, motor
intacto, Studio Lite 1:1 oscuro, ABI Blood v5/v11/v12/v13/v14 y
`liucast diagnose`. Toolchain del corte: Blood 0.0.30. Fuera de este
corte: 50 % Blood, EMITIR a proveedores, mux HEVC en vivo, SRT/WHIP,
macOS y runtime Windows. La UI clara y el modal «Primer uso» no forman
parte del árbol activo.
Para continuar el diseño, partir de cero: la UI definitiva no debe heredar
pixel art, tipografía pixelada ni estética retro. Los prompts antiguos que
piden ese estilo se conservan solo como historial.

> Auditoría de solo lectura del workspace `liucast/`, realizada el 2026-12-26.
> Este documento no sustituye a `HANDOFF_OPT.md`: consolida su contenido, lo
> contrasta con los manifiestos, el código fuente y las salidas de verificación,
> y añade la bitácora y las plantillas de continuidad.
>
> **Nota de actualización (fase 45, 2026-12-29):** las cifras de esta auditoría
> (25 crates, 47 `.rs`, versión `0.1.0`, ausencia de `.git`/CHANGELOG) describen
> el estado en la fecha de auditoría. Estado vigente: workspace `0.2.0` con
> **30 crates**, 122 `.rs`, 619 atributos `#[test]` (603 passed + 12 ignored en
> CI simulada de la fase 45), 85 marcadores `TODO(opt-hw)` en `crates/*.rs`,
> paquetes Blood `core`/`probe`/`probe-win`, release `v0.2.0` publicado, web en
> `web/` (dominio `liucast.lol`) y documentación (`HANDOFF_OPT.md`,
> `BITACORA_PROMPTS_Y_CAMBIOS.md`, `CHANGELOG.md`, este archivo) en la raíz de
> `liucast/`. La fase 45 añade LUT 1D/3D `.cube`, chroma/luma key, espacios de
> color BT.709/BT.2020 con transferencia SDR/PQ/HLG etiquetada, `PixelFormat::P010`
> (contrato) y la `FilterChain` de `record-live` (flags CLI + nodos del grafo).
> Para el estado actual prevalecen `HANDOFF_OPT.md` y
> `BITACORA_PROMPTS_Y_CAMBIOS.md`.

## 0. Método, alcance y convenciones

### Árbol inspeccionado

La raíz auditada es:

```text
/home/marcy/Desktop/streamlabs linux blood/
├── HANDOFF_OPT.md
├── PROJECT_CONTEXT_AND_PROMPTS.md   # este informe
└── liucast/
    ├── Cargo.toml                   # workspace de 25 miembros
    ├── Cargo.lock                   # solo paquetes internos; sin terceros
    ├── README.md
    ├── .gitignore
    ├── blood/
    │   ├── probe/                   # ABI/FFI ejecutable, toolchain 0.0.23
    │   └── core/                    # reglas puras Blood, sin enlace con Rust
    ├── crates/                      # 25 crates Rust, incluido xtask
    └── docs/
        ├── blood-rust-boundary.md
        ├── phase1.md                # histórico del prototipo GStreamer/GTK
        ├── phase2.md                # histórico del prototipo GStreamer/GTK
        └── phase3.md                # histórico del prototipo GStreamer/GTK
```

Se indexaron **84 archivos activos del workspace, más `HANDOFF_OPT.md`**
(85 archivos en total), sin contar `target/` ni este informe:

| Tipo | Cantidad | Observación |
|---|---:|---|
| Rust `.rs` | 47 | Incluye `build.rs` y el test de integración de Blood. |
| Blood `.blood` | 4 | Dos paquetes: `probe` y `core`. |
| `Cargo.toml` | 26 | Uno de workspace y 25 de crates. |
| Markdown en `docs/` | 4 | Uno vigente para FFI y tres históricos. |
| `README.md`, `Cargo.lock`, `.gitignore` | 3 | Raíz de `liucast/`. |
| **Total workspace** | **84** | `target/` excluido. |

No hay archivos `.s`, `.S`, `.asm`, `asm!`/`global_asm!`, scripts `.sh`, Python,
JavaScript, C/C++ ni manifiestos de dependencias externas en el workspace
activo. Tampoco hay un repositorio `.git` ni un changelog: la bitácora se
reconstruye desde documentación, código y comentarios, **no desde commits**.

`README.md` y `HANDOFF_OPT.md` mencionan `legacy/` como depósito del prototipo
C/GStreamer/GTK. **Ese directorio no existe en el árbol suministrado para esta
auditoría**; se trata únicamente como referencia histórica de exclusión y no se
indexa como código activo.

### Etiquetas de estado

- **Funcional end-to-end:** existe una ruta ejecutable y probada dentro del
  workspace. No implica por sí sola captura, compresión o ingest real.
- **Detectado sin sesión real:** hay sonda de runtime/dispositivo, pero no se
  abre una sesión de captura o codificación.
- **Contrato sin medios:** existen tipos, serialización, señalización o pruebas
  de protocolo, pero no una sesión multimedia completa.
- **No implementado:** la capacidad necesaria no existe; el código debe fallar
  explícitamente en vez de simular éxito.

Las afirmaciones de “PASS” de este documento proceden de comandos ejecutados
durante esta auditoría. Las afirmaciones de estado de backends proceden de los
enums, textos de disponibilidad y pruebas del código, no de una suposición sobre
el hardware.

---

# 1. Resumen ejecutivo del proyecto

## Propósito

**LiuCast** es una aplicación de streaming y grabación, inicialmente orientada a
Linux y con estructura portable a Windows. La base actual prioriza:

1. estabilidad y errores explícitos;
2. separación entre núcleo, HAL, codecs, contenedores, captura, encoding,
   transporte y control;
3. preparación para detección de hardware y selección de encoder;
4. conectores de plataformas, doble lienzo/multistreaming y widgets;
5. una frontera sustituible Blood↔Rust.

El binario de usuario se llama `liucast`; el crate `xtask` centraliza la
verificación. En la fecha de auditoría la versión de todos los crates era
`0.1.0` (hoy `0.2.0`), edición Rust 2021, licencia `GPL-3.0-only`.

## Restricción de stack

- **Únicamente Blood, Rust y, cuando esté justificado en el futuro, Assembly.**
- Blood queda fijado por `blood/probe/package.blood` y
  `blood/core/package.blood` a **toolchain `0.0.23`**.
- No hay dependencias de terceros: en la fecha de auditoría `Cargo.lock`
  contenía únicamente los 24 paquetes `liucast-*` y `xtask`, todos internos
  (hoy 30 crates en el workspace, igualmente sin terceros).
- Se permite FFI con APIs del sistema operativo, encapsulada en módulos
  concretos; no se permite reintroducir GStreamer, GTK, wrappers multimedia en C
  ni simular backends inexistentes.
- No hay Assembly actualmente. Los puntos candidatos están marcados con
  `// TODO(opt-hw):`, pero no hay mediciones que justifiquen escribirlo.

## Objetivos de plataforma

| Objetivo Rust | SO/arquitectura | Estado de compilación | Ejecución real |
|---|---|---|---|
| `x86_64-unknown-linux-gnu` | Linux x64 | `check` + Clippy PASS | Tests, self-test, Blood y llavero ejecutados en el host. |
| `aarch64-unknown-linux-gnu` | Linux ARM64 | `check` + Clippy PASS | No ejecutado; Blood usa stub en la matriz. |
| `x86_64-pc-windows-msvc` | Windows x64 | `check` + Clippy PASS; DLL Blood compilada/validada (`xtask windows-dll`) | No ejecutado nativamente. |
| `aarch64-pc-windows-msvc` | Windows ARM64 | `check` + Clippy PASS; DLL Blood compilada/validada (`xtask windows-dll`) | No ejecutado nativamente. |

`liucast-hal` contiene nombres para macOS y arquitecturas desconocidas, pero eso
**no equivale a soporte verificado** ni forma parte de la matriz exigida.

## Estado funcional real

### Funcional end-to-end dentro del workspace

| Área | Qué está realmente probado |
|---|---|
| Bitstreams y códecs | H.264 SPS/PPS/avcC, H.265 VPS/SPS/PPS/hvcC, AV1 sequence header/av1C, VP9 vpcC, AAC-LC ASC/ADTS, OpusHead/OpusTags, FLAC STREAMINFO y PCM; Annex-B/length-prefixed, OBU, PTS/DTS y composition offsets. |
| Software de referencia | Captura sintética RGBA/PCM, encoder RAW/PCM, mezclador básico y grabación MKV. **No comprime audio ni vídeo.** |
| Contenedores | MKV con pistas comprimidas declaradas y paquetes; FLV limitado a H.264/AAC; fMP4 con init segment/fragments. Los tests usan paquetes generados, no la salida de un encoder real. |
| Multistreaming | Dos salidas con lienzos, bitrate y FPS configurados independientemente; colas acotadas, `DropNewest`, workers, reconexión/backoff, métricas y prueba de que una salida lenta no bloquea a otra. |
| Doble lienzo | Escalado/recorte/letterbox RGBA 16:9 ↔ 9:16 con preservación de PTS/DTS. No hay conversión de frame rate ni resampleo de audio por salida. |
| RTMP | Handshake, connect/publish, AMF0, chunking, FLV y sink TCP probados a nivel de protocolo. **No validado contra Twitch, YouTube ni otro ingest externo.** |
| OAuth | Authorization Code + PKCE S256, `state`, loopback, exchange/refresh por HTTP local y tokens mediante `SecretStore`. |
| Secretos | `MemorySecretStore` y llavero real del host Linux probados. Windows Credential Manager compila, pero no se ejecutó en Windows. |
| `hw-probe` | Enumeración PCI/GPU en Linux, VRAM y enlace PCIe cuando sysfs los expone, selección composición/encoder, caché JSON con fingerprint ligero y perfiles recomendados. |
| Plataformas | Descriptores Twitch/YouTube/TikTok/RTMP/RTMPS, validación offline, construcción de planes de salida y credenciales en `SecretStore`. |
| Widgets | Layout JSON versionado, placements por lienzo, snap, drag/resize, bus con colas acotadas y conector mock offline. Es **headless**, sin renderer nativo. |
| Replay | Ring buffer en memoria por tiempo/bytes, alineación a keyframes y exportación mediante `PacketRecorder` a MKV/FLV/fMP4. |
| Control | Perfiles, escenas, fuentes, salidas, selección de encoder, arranque/parada, inyección de paquetes, telemetría y aplicación de recomendaciones HW. |
| Blood↔Rust | Round-trip en ambos sentidos, callbacks, buffers cortos, hilos, traps, payloads vacíos/binarios/grandes y llamadas repetidas en Linux x64. |

### Detectado sin sesión real

| Backend | Estado comprobable en código |
|---|---|
| VA-API, Vulkan Video, V4L2/M2M | Sonda Linux por dispositivos/librerías; `Availability::Detected` como máximo. No hay sesión de encode. |
| NVENC, AMD AMF, Intel QSV | Detección por entry points/librerías; sin sesión de encode. |
| Media Foundation, DXGI | Sonda Windows por DLL y DXGI Desktop Duplication/WASAPI `Live` compilados (sin ejecución nativa). |
| PipeWire, xdg-desktop-portal/Wayland, DRM/KMS, V4L2, ALSA | Detección por sockets, sesión o dispositivos; sin negociación de portal, nodos, DMA-BUF, ioctls ni PCM real. |
| DXGI Desktop Duplication, WGC, WASAPI | DXGI Desktop Duplication y WASAPI `Live` compilados para x64/ARM64 (sin ejecución nativa); WGC sigue en contrato/sonda. TLS Windows carga roots del sistema vía `crypt32`. DLL de Blood compilada/validada con `xtask windows-dll` (sin ejecución nativa). |

Los perfiles de `hw-probe` permanecen **`Unverified`**. Detectar una GPU o una
librería no demuestra que un encoder funcione ni que pueda sostener 1080p60.

### Contrato sin medios / no implementado

| Capacidad | Estado real |
|---|---|
| RTMPS | `RtmpsSink` y contrato `TlsConnector` existen; `NoTls` devuelve error. **TLS no implementado**, por lo que RTMPS queda `Unavailable`. |
| SRT | Paquetes data/control y estructuras de handshake. Sin caller/listener, ACK/NAK, recuperación de pérdida, reloj ni cifrado de sesión. |
| WHIP/WebRTC | HTTP/SDP offer/answer. Sin ICE, DTLS, SRTP, pacing ni medios. |
| OAuth de producción | HTTPS/TLS bloqueado por la ausencia de TLS. Solo contrato HTTP local. TikTok además exige acceso/scopes aprobados. |
| Encoders comprimidos | No hay encoder H.264/H.265/AV1/VP9 software ni sesiones hardware reales. `record` falla explícitamente si se pide compresión sin backend `Live`. |
| Captura nativa | Solo la fuente sintética es `Live`. No hay captura real de escritorio, cámara o audio del SO. |
| UI nativa | Modelo/eventos/backend headless. No hay ventana, renderer Wayland, puntero nativo ni superficies gráficas. |
| Chat/alertas/donaciones en vivo | Hay bus y `MockConnector`; no hay conectores de red reales ni autenticación de eventos en vivo. |

### Criterios de producto todavía no demostrados

No existe una prueba portable actual de:

- inicio de una persona nueva en menos de un minuto;
- 1080p60 durante una hora;
- deriva/desincronización A/V;
- menos de 0,1 % de cuadros perdidos;
- grabación local continua ante fallo real de red o de un widget;
- grabación real de escritorio y audio del sistema/micrófono.

Esos resultados sí aparecen descritos para el **prototipo histórico
GStreamer/GTK** en `docs/phase1.md`–`phase3.md`, pero no son transferibles al
workspace portable actual y `legacy/` no está presente para revalidarlos.

---

# 2. Mapa de arquitectura y módulos

## 2.1 Grafo por capas

```text
app / ui / xtask
       │
       ▼
control ───────────────► hw-probe ─► encoder / codec / hal / sys
  │  │  │                         
  │  │  └──────────────► transport ─► stream / rtmp / net / container
  │  └─────────────────► capture ───► codec
  └────────────────────► media ─────► container / mkv / core

platform ─► auth / secrets / rtmp / stream / codec
widget ───► core / encoding
replay ───► media / container / codec

Blood: blood/probe ◄── ABI C / staticlib o DLL dinámica ──► crates/blood
       blood/core  ── reglas puras; todavía no enlazadas con Rust
```

No hay ciclos en las dependencias declaradas de Cargo. `core`, `encoding` y
`codec` son `no_std` y prohíben `unsafe_code`; el resto usa `std` cuando necesita
SO, hilos, red o archivos.

## 2.2 Inventario de módulos y dependencias internas

En la columna de dependencias se omite el prefijo `liucast-`; `—` significa sin
dependencias internas. “FFI SO” indica llamadas nativas encapsuladas, no una
dependencia externa.

| Ruta | Lenguaje / archivos | Responsabilidad principal | FFI/ABI | Dependencias internas |
|---|---|---|---|---|
| `crates/core` | Rust; `src/lib.rs` | Dominio `no_std`: escenas, fuentes, geometría, IDs y destinos. | Sin FFI; `forbid(unsafe_code)`. | — |
| `crates/encoding` | Rust; 5 archivos | `ByteReader/Writer`, varints, Base64, URL y JSON internos. | Sin FFI; `no_std`. | — |
| `crates/codec` | Rust; 6 archivos | Códecs, perfiles, headers, bitstream, frames y paquetes PTS/DTS. | Sin FFI; `no_std`. | — |
| `crates/hal` | Rust; `src/lib.rs` | Contratos OS/arch, reloj, FS, paths, entorno y sustitutos deterministas. | Contratos; sin FFI directa. | — |
| `crates/sys` | Rust; `src/lib.rs` | Implementaciones de paths, entorno, CPU y GPU del sistema. | Windows Shell/COM; Linux sysfs; CPUID portable. | `hal` |
| `crates/blood` | Rust + Blood; `build.rs`, `src/lib.rs`, test | Runtime/loader y prueba ABI Blood↔Rust. | **Linux staticlib; Windows DLL dinámica.** | Blood `probe` en build. |
| `crates/secrets` | Rust; `src/lib.rs` | Secretos en memoria, kernel keyring Linux y Credential Manager. | Linux `syscall`; Windows `advapi32`. | — |
| `crates/net` | Rust; `src/lib.rs` | `Transport`, TCP, transporte en memoria y contrato TLS. | `std::net`; sin TLS real. | — |
| `crates/rtmp` | Rust; 5 archivos | URL RTMP, AMF0, chunks y cliente connect/publish. | Sobre `Transport`; sin FFI. | `encoding`, `net` |
| `crates/mkv` | Rust; `src/lib.rs` | EBML/Matroska streaming (Segment unknown-size, un cluster inmediato por bloque, sin `Duration`), parser tolerante a truncamiento, pistas. | Sin FFI. | `codec`, `encoding` |
| `crates/container` | Rust; `lib.rs`, `flv.rs`, `fmp4.rs` | Trait `Muxer`, FLV, fMP4 fragmentado por keyframes (`flush_fragment`, `parse_fmp4`), adaptador MKV y empaquetado; integración `ffprobe_tolerance.rs`. | Sin FFI. | `codec`, `encoding`, `mkv` |
| `crates/encoder` | Rust; `lib.rs`, `native.rs` | Registro, negociación, fallback y software RAW/PCM. | Linux `dlopen/dlsym`; Windows `LoadLibraryW`. | `codec` |
| `crates/capture` | Rust; `lib.rs`, `native.rs` | Fuentes sintéticas, sondas nativas y mezclador de audio. | Linux FS/entorno; Windows DLL probes. | `codec` |
| `crates/stream` | Rust; `src/lib.rs` | Multistreaming, doble lienzo, colas, workers, reconexión y métricas. | Hilos/canales `std`; sin FFI. | `codec`, `video` |
| `crates/video` | Rust; 8 archivos + `simd/{x86,neon}.rs` | Color BT.709/BT.2020 L/F, Bayer 4x4/8x8 + ruido, blend premultiplicado, crop/scale bilineal/bicúbico, NV12, SIMD AVX2/SSE4.1/NEON bit-exacto y composición determinista 16:9+9:16. | Intrinsics x86_64/aarch64 con detección runtime; sin FFI. | `codec`, `log` |
| `crates/transport` | Rust; `lib.rs`, `srt.rs`, `whip.rs` | RTMP/RTMPS, contratos SRT y WHIP, sinks de paquetes. | Sobre TCP/`Transport`; sin FFI directa. | `codec`, `container`, `encoding`, `net`, `rtmp`, `stream` |
| `crates/auth` | Rust; `src/lib.rs` | OAuth/PKCE, SHA-256, loopback HTTP y tokens. | HTTP sobre `net`; sin TLS. | `encoding`, `net`, `secrets` |
| `crates/control` | Rust; `src/lib.rs` | Fachada de estudio: escenas, salidas, encoder, telemetría y perfiles HW. | Sin FFI directa. | `capture`, `codec`, `container`, `core`, `encoder`, `hw-probe`, `stream`, `transport` |
| `crates/media` | Rust; `src/lib.rs` | Recorder sintético, `PacketRecorder` y finalización MKV/FLV/fMP4. | Archivos/hilos `std`. | `codec`, `container`, `core`, `mkv` |
| `crates/hw-probe` | Rust; `src/lib.rs` | GPU/PCI/VRAM/PCIe, fingerprint, caché y recomendación. | Linux sysfs; sin FFI multimedia. | `codec`, `encoder`, `encoding`, `hal`, `sys` |
| `crates/platform` | Rust; `src/lib.rs` | Descriptores, validación, planes y credenciales por plataforma. | Sin red; sin FFI directa. | `auth`, `codec`, `rtmp`, `secrets`, `stream` |
| `crates/widget` | Rust; `lib.rs`, `json.rs` | Layouts, snap/drag/resize, eventos, bus y mock offline. | Sin FFI; persistencia JSON. | `core`, `encoding` |
| `crates/replay` | Rust; `src/lib.rs` | Ring buffer y exportación de clips. | Sin FFI. | `codec`, `container`, `media`; dev: `mkv` |
| `crates/ui` | Rust; `src/lib.rs` | Modelo/eventos UI y backend headless. | Sin FFI; `NativeBackend` devuelve unsupported. | `core` |
| `crates/app` | Rust; `src/main.rs` | CLI `liucast`, composición de módulos y smoke tests. | Sin FFI directa. | `auth`, `blood`, `capture`, `codec`, `container`, `control`, `encoder`, `hw-probe`, `media`, `mkv`, `net`, `platform`, `replay`, `stream`, `sys`, `transport`, `ui`, `widget` |
| `crates/xtask` | Rust; `src/main.rs` | `verify` y matriz de cuatro objetivos. | Invoca Cargo, rustup y Blood. | — |
| `blood/probe` | Blood 0.0.23; 2 archivos | Sonda ABI, callbacks, hilos, traps y round-trip. | Exports `liucast_blood_probe`, `liucast_blood_probe_pure`; import `liucast_host_emit`. | Runtime Blood/Rust. |
| `blood/core` | Blood 0.0.23; 2 archivos | `clamp01`, snap, fit y formato de duración puros. | Sin enlace con Rust todavía. | — |

## 2.3 Contrato Blood/Rust y variantes por objetivo

La frontera está especificada en `liucast/docs/blood-rust-boundary.md`:

- no cruzan tipos Rust/Blood directamente, solo `(puntero, longitud)`;
- puntero nulo únicamente con longitud cero;
- buffers mutables exclusivos durante la llamada;
- comprobación de trap por hilo y registro con
  `blood_thread_enter`/`blood_thread_leave`;
- no enviar secretos, tokens, frames de vídeo ni audio por esta ABI;
- Blood no debe ejecutarse en hilos multimedia/red;
- la futura ABI de negocio debe versionar comandos y eventos.

`crates/blood/build.rs` selecciona:

| Objetivo | Target Blood | Emisión | Entrada | Enlace |
|---|---|---|---|---|
| Linux x64 | `linux-x64` | `staticlib` | `liucast_blood_probe.probe` | `libliucast_blood_probe.a`; callback Rust→Blood→Rust. |
| Linux ARM64 | `linux-arm64` | `staticlib` | `liucast_blood_probe.probe` | Compilación prevista; la matriz usa stub por `LIOCAST_BLOOD_SKIP_BUILD=1`. |
| Windows x64 | `windows-x64` | `cdylib` | `liucast_blood_probe.probe_pure` | DLL opcional cargada con `LoadLibraryW`/`GetProcAddress`. |
| Windows ARM64 | `windows-arm64` | `cdylib` | `liucast_blood_probe.probe_pure` | Igual; loader compilado, DLL no ejecutada. |

El documento de frontera registra compiler `#304e45c1` y SHA-256 del toolchain
`22bc7b4896607dfc0d69dab91db54416b94367b81646e77d12054f682866ec9a`.

## 2.4 Contratos de datos de producto

### Perfil hardware (`crates/hw-probe`)

`HardwareProfile` contiene:

```text
schema_version, probe_id, generated_at_unix_ms,
fingerprint { os, kernel, arch, pci_devices, drivers, backend_versions },
gpus [{ id/PCI, vendor_id, device_id, name, integrated,
        vram_total_bytes, pci_link, backends }],
recommendation {
  composition_gpu, encoder_gpu, encoder_backend,
  profiles, rationale, warnings
},
cache { state, path, reason }
```

- `EstimateSource`: `Sysfs`, `Theoretical`, `Measured`, `Unknown`.
- `ValidationState`: `Unverified`, `ProbePassed`, `ProbeFailed`.
- `CacheState`: `Fresh`, `Miss`, `Stale`, `Invalidated`, `Disabled`.
- Perfiles por defecto:
  - `twitch-youtube-1080p60`: 1920×1080@60, H.264 + AAC-LC, 6000 kbps vídeo,
    160 kbps audio, CBR, keyframe 120, B-frames 0, `Unverified`.
  - `tiktok-vertical-1080x1920-30`: 1080×1920@30, H.264 + AAC-LC,
    4500 kbps vídeo, 128 kbps audio, CBR, keyframe 60, B-frames 0,
    `Unverified`.
- Caché por defecto: `<cache_dir>/liucast/hw-profile.json`, TTL 24 h. El
  fingerprint ligero usa PCI/driver/kernel; cambios de runtime pueden requerir
  `--refresh` o expiración del TTL.

### Widget y layout (`crates/widget`)

```text
Widget {
  id, kind, event_source, placements[], config, enabled
}
WidgetPlacement {
  canvas_id,
  rect: NormalizedRect { x, y, width, height },  # coordenadas 0..1
  anchor, min_size, snap, z_index, visible
}
EventSource {
  connector_id,
  topic: Chat | Alerts | Donations | Metrics | StreamState | Custom,
  filter { author_contains, min_amount_cents, include_mock },
  credential_ref
}
CanvasSpec { id, width, height, safe_area }
SnapPolicy {
  enabled, snap_to_edges, snap_to_center, snap_to_widgets,
  snap_to_safe_areas, grid_px=8, threshold_px=8
}
WidgetEvent {
  schema_version, sequence, timestamp_ns, source,
  kind, payload, origin: Live | Mock
}
```

`WidgetLayout` usa `LAYOUT_SCHEMA_VERSION = 1`; cada widget puede tener una
colocación distinta por lienzo. El bus entrega a colas acotadas y contabiliza
drops por suscriptor sin bloquear a los demás. `credential_ref` es una
referencia lógica; no debe contener el secreto.

---

# 3. Verificación y matriz actual

## 3.1 Comandos exactos

Desde `liucast/`:

```sh
export PATH="$HOME/.blood/bin:$PATH"

cargo run -p xtask -- verify
cargo run -p xtask -- matrix

# Prueba real del llavero, separada porque está marcada #[ignore]:
cargo test -p liucast-secrets -- --ignored --test-threads=1
```

`verify` ejecuta, según `crates/xtask/src/main.rs`:

1. `cargo fmt --all -- --check`;
2. `cargo clippy --workspace --all-targets -- -D warnings`;
3. `cargo test --workspace -- --test-threads=1`;
4. `cargo run -q -p liucast-app -- self-test`;
5. `blood check`, `blood test` y `blood lint` en `blood/probe` y `blood/core`.

`matrix` ejecuta por objetivo:

```text
cargo check --workspace --all-targets --target <triple>
cargo clippy --workspace --all-targets --target <triple> -- -D warnings
```

En objetivos cruzados establece `LIOCAST_BLOOD_SKIP_BUILD=1`. Existe además
`cargo run -p xtask -- matrix --allow-missing`, que permite continuar si falta
el `std` de algún target; **no se usó** para obtener el 4/4 de esta auditoría.

## 3.2 Resultados ejecutados en esta auditoría

| Verificación | Linux x64 | Linux ARM64 | Windows x64 | Windows ARM64 |
|---|---|---|---|---|
| `cargo check --all-targets` | PASS | PASS | PASS | PASS |
| Clippy `-D warnings` | PASS | PASS | PASS | PASS |
| Tests Rust de runtime | **373 passed, 0 failed, 11 ignored** | No ejecutados | No ejecutados | No ejecutados |
| Llavero real explícito | **1 passed** | No ejecutado | No ejecutado | No ejecutado |
| Self-test MKV | **PASS: 2 pistas, 8 bloques** | No ejecutado | No ejecutado | No ejecutado |
| Blood `check`/`test`/`lint` | **PASS: 1 test probe + 3 core; lint limpio** | Stub Rust; no ejecutado | Loader + DLL `liucast_blood_probe.dll` compilada y validada (`xtask windows-dll`); sin ejecución nativa | Loader + DLL compilada y validada (`xtask windows-dll`); sin ejecución nativa |
| Validación de drivers/GPU/ingest | No realizada | No realizada | No realizada | No realizada |

El test ignorado de llavero es `secrets::tests::system_store_has_a_backend_on_supported_targets`,
que requiere un llavero accesible y desbloqueado. El resto de ignorados son
pruebas de hardware/red reales (`real_amd_h264_smoke`, `real_amd_hevc_smoke`,
`real_amd_av1_reports_unsupported`, `real_preflight_host_checks`,
`real_portal_video_and_alsa_audio_capture`, handshakes TLS reales y
microbenchmarks de perfil). En la ejecución explícita del llavero terminó con
`1 passed; 1 filtered out`.

### Conteo Rust por crate

Hay **384 tests Rust anotados**; la ejecución normal del workspace da **373 PASS
+ 11 ignored** (`cargo test --workspace -- --test-threads=1`, exit 0).

| Crate | Tests | Crate | Tests |
|---|---:|---|---:|
| `app` | 26 | `media` | 6 |
| `audio` | 25 | `mkv` | 5 |
| `auth` | 11 | `net` | 44 |
| `blood` | 7 (1 unit + 6 integración) | `platform` | 7 |
| `capture` | 8 | `replay` | 3 |
| `codec` | 29 | `rtmp` | 8 |
| `container` | 10 (8 unit + 2 integración `ffprobe`) | `secrets` | 2 (1 ignored) |
| `control` | 6 | `stream` | 9 |
| `core` | 4 | `sys` | 3 |
| `encoder` | 26 | `transport` | 10 |
| `encoding` | 6 | `ui` | 23 |
| `hal` | 2 | `ui-core` | 15 |
| `hw-probe` | 7 | `video` | 62 |
| `log` | 6 | `widget` | 6 |
|  |  | `xtask` | 8 |

## 3.3 Qué no demuestra la matriz

- No ejecuta binarios ARM64 ni Windows.
- No valida la DLL de Blood ni el keyring de Windows.
- No prueba VA-API, NVENC, AMF, QSV, Media Foundation, DXGI, PipeWire,
  Wayland, ALSA, DXGI Desktop Duplication, WGC o WASAPI.
- No prueba TLS, RTMPS, OAuth de producción, SRT o WHIP con medios.
- No mide rendimiento, temperatura, VRAM efectiva, latencia, dropped frames ni
  sincronización A/V.
- El self-test MKV usa la ruta sintética/RAW; no demuestra compresión real.

## 3.4 Discrepancias documentales detectadas

1. `README.md` línea 110 contiene
   `cargo test -p liucast-secrets -- --ignored -- --test-threads=1`.
   El segundo `--` hace que libtest trate `--test-threads=1` como filtro y puede
   dejar el test fuera. El comando verificado es el de la sección 3.1, con un
   solo `--`.
2. `README.md` dice en el bloque general de UI que no hay persistencia de
   layout. La persistencia **headless** sí existe y está probada en
   `liucast-widget`; lo que no existe es una UI nativa que la presente.
3. `HANDOFF_OPT.md` enumera `codec/src/bitstream.rs` y RTMPS/TLS entre los hot
   paths, pero no hay un marcador literal `TODO(opt-hw)` en esos símbolos. Se
   catalogan abajo como “mencionados en handoff sin marcador”.
4. Los documentos `docs/phase1.md`–`phase3.md` son históricos y describen
   GStreamer/GTK. No deben usarse como evidencia del estado portable.

---

# 4. Catálogo de `TODO(opt-hw)` y cuellos de botella

## 4.1 Conteo y criterio

Se encontraron **60 marcadores literales en 32 archivos**. No se cuentan las
menciones de README/HANDOFF. Las prioridades son de relevo para la fase de
optimización, **no autorización para optimizar antes de tener la funcionalidad
real y perfiles medidos**:

- **P0:** ruta multimedia crítica o prerrequisito de estabilidad/sincronización.
- **P1:** red, contenedores, replay, FFI o cifrado con impacto probable.
- **P2:** código frío, arranque, UI headless o microprimitivas.

## 4.2 Marcadores literales

| Prioridad | Archivo:línea | Símbolo | Categoría | Trabajo señalado |
|---|---|---|---|---|
| P2 | `liucast/crates/encoding/src/binary.rs:79` | `ByteWriter::push_var_u64` | SIMD | Fast path de ancho fijo o batch vectorizado si el varint se vuelve caliente. |
| P2 | `liucast/crates/encoding/src/binary.rs:176` | `ByteReader::read_var_u64` | SIMD | Desenrollado 1–10 bytes o SIMD por lotes. |
| P2 | `liucast/crates/encoding/src/base64.rs:6` | `base64_encode` | SIMD | Lookup tables/SIMD para OAuth o thumbnails. |
| P2 | `liucast/crates/encoding/src/base64.rs:32` | `base64_decode` | SIMD / memoria | Validación SIMD y buffers de decodificación preasignados. |
| P2 | `liucast/crates/encoding/src/url.rs:6` | `percent_encode` | SIMD | Escaneo de delimitadores/escapes. |
| P2 | `liucast/crates/encoding/src/url.rs:23` | `percent_decode` | SIMD / memoria | Buffer dimensionado y decodificación hex SIMD. |
| P2 | `liucast/crates/encoding/src/json.rs:134` | `Parser::parse_value` | SIMD | Whitespace/structural scanning para payloads grandes. |
| P2 | `liucast/crates/sys/src/lib.rs:127` | `known_folder_videos` | HAL/FFI | Cachear la ruta Windows; evitar COM por frame/UI. |
| P2 | `liucast/crates/sys/src/lib.rs:210` | `CpuFeatures::detect` | HAL/captura | Cachear CPUID; no ejecutarlo por frame. |
| P2 | `liucast/crates/sys/src/lib.rs:235` | `detect_gpus` | HAL/captura | Evitar reescaneo sysfs y cachear por dispositivo/driver. |
| P1 | `liucast/crates/net/src/lib.rs:39` | `TcpTransport::connect` | I/O / zero-copy | Evaluar async/batched I/O solo con carga real de streaming. |
| P1 | `liucast/crates/net/src/lib.rs:86` | `TcpTransport::flush` | zero-copy / I/O | Salida vectorial/por lotes si domina el coste de syscalls. |
| P1 | `liucast/crates/rtmp/src/amf.rs:42` | `encode_value` | zero-copy | Buffers reutilizables para strings/objetos AMF0. |
| P1 | `liucast/crates/rtmp/src/amf.rs:89` | `decode_value` | zero-copy | Strings prestados y colecciones reutilizables. |
| P1 | `liucast/crates/rtmp/src/chunk.rs:40` | `RtmpChunkWriter::encode_message` | zero-copy | Scratch buffers y vectored writes. |
| P1 | `liucast/crates/rtmp/src/chunk.rs:97` | `RtmpChunkDecoder::read_message` | zero-copy / I/O | Buffered reads para evitar lecturas diminutas. |
| P1 | `liucast/crates/mkv/src/lib.rs:273` | `MkvMuxer::write_frame_with_duration` | zero-copy | Un cluster inmediato por bloque con 3 allocs; reutilizar scratch buffers y `writev`. |
| P2 | `liucast/crates/mkv/src/lib.rs:719` | `next_header` / `next_element` / `parse_mkv` | SIMD / I/O | Buffered skipping y escaneo estructural EBML; el parser ya tolera truncamiento. |
| P2 | `liucast/crates/media/src/lib.rs:504` | `SyntheticCapture::video_frame` | HAL/captura / SIMD | Pool de frames o generador tipo memset; solo afecta a la ruta sintética. |
| P1 | `liucast/crates/media/src/lib.rs:535` | `SyntheticSession::start` | HAL/captura / timer | Timer monotónico/absolute sleep para reducir jitter. |
| P2 | `liucast/crates/media/src/lib.rs:631` | `SyntheticSession::bytes_written` | atomic / memoria | Revisar `Arc` y contención de caché si aparecen muchos productores. |
| P2 | `liucast/crates/secrets/src/lib.rs:213` | `linux_keyring::set` | FFI/ABI | Reducir cruces syscall sin agrupar bytes sensibles. |
| P2 | `liucast/crates/secrets/src/lib.rs:236` | `linux_keyring::get` | FFI/ABI | Cachear IDs de clave, nunca payloads. |
| P1 | `liucast/crates/secrets/src/lib.rs:341` | `CredentialW` | FFI/ABI | Validar tamaño/alineación de la ABI Windows en CI; mantener layout aislado. |
| P2 | `liucast/crates/secrets/src/lib.rs:373` | `windows_credentials::set` | FFI/ABI | Sacar llamadas de latencia del hilo UI; no sustituir por Assembly. |
| P2 | `liucast/crates/secrets/src/lib.rs:401` | `windows_credentials::get` | FFI/ABI | Evitar copias plaintext de larga vida al reutilizar buffers. |
| P1 | `liucast/crates/blood/src/lib.rs:201` | `BloodRuntime::probe_raw` | FFI/ABI | Agrupar comandos antes de considerar thunks Assembly. |
| P1 | `liucast/crates/blood/src/lib.rs:364` | `WindowsLibrary::open` | FFI/ABI | Cachear handles/símbolos y agrupar llamadas. |
| P2 | `liucast/crates/codec/src/video.rs:9` | `video_config` | SIMD | Solo si hay churn de parameter sets; hoy es código frío. |
| P0 | `liucast/crates/encoder/src/lib.rs:276` | `SoftwareSession::encode_video` | SIMD / zero-copy | Pool de frames, AVX2/SSE2 x64, NEON ARM64 y superficies GPU. |
| P1 | `liucast/crates/container/src/lib.rs:134` | `packetize_for_container` | SIMD / zero-copy | Buffers length-prefixed reutilizables y escaneo start-code/ADTS. |
| P1 | `liucast/crates/container/src/flv.rs:109` | `FlvMuxer::write_packet` | zero-copy | Scratch buffers y escritura por lotes de tags. |
| P1 | `liucast/crates/container/src/fmp4.rs:476` | `Fmp4Muxer::flush_fragment` / `write_packet` | zero-copy | Muestras copiadas a `pending` y escritas una a una; `writev`, reutilizar buffers y `sidx`/`mfra` para HLS/DASH. |
| P0 | `liucast/crates/stream/src/lib.rs:381` | `MultiStream::broadcast` | ring-buffer / zero-copy | `Arc` compartido y colas acotadas lock-free en vez de clonar por salida. |
| P0 | `liucast/crates/stream/src/lib.rs:454` | `scale_rgba` | SIMD / zero-copy | Delegado a `liucast-video` (`scale_frame` bilineal SIMD); siguiente paso GPU/Vulkan/D3D11 con importación zero-copy. |
| P0 | `liucast/crates/video/src/composite.rs` | `compose_rgba` / `compose_dual` / `Compositor` | zero-copy / pool | Pool de frames, DMA-BUF/VA-API surface import y shaders GPU con oráculo bit-exacto contra `compose_dual`. |
| P0 | `liucast/crates/video/src/scale.rs` | `scale_bilinear_into` / `scale_bicubic_into` | SIMD / pool | Escalado escalar con `Vec` intermedio por llamada; vectorizar Q8/Q12 (AVX2/SSE4.1/NEON) y reutilizar buffers. |
| P1 | `liucast/crates/video/src/simd/x86.rs` / `neon.rs` | `blend_row_*` / `rgba_to_nv12_*` | SIMD | Implementado y verificado bit a bit (AVX2/SSE4.1/NEON); pendiente `apply_effects_plane` SIMD y 10-bit/P010 BT.2020. |
| P0 | `liucast/crates/capture/src/lib.rs:201` | `SyntheticVideoSource::next_frame` | HAL/captura / zero-copy | Sustituir la fuente de prueba por DMA-BUF/D3D11 y conversión real. |
| P0 | `liucast/crates/capture/src/lib.rs:440` | `AudioMixer::mix` | SIMD / ring-buffer | Acumulación SIMD/NEON y ring buffers SPSC. |
| P1 | `liucast/crates/transport/src/lib.rs:174` | `send_rtmp_packet` | zero-copy | Scratch buffers, `writev` y serialización FLV/AMF por lotes. |
| P1 | `liucast/crates/auth/src/lib.rs:670` | `sha256::digest` | TLS/cifrado | SHA-NI/AVX2 x64 y ARMv8 SHA2, conservando referencia escalar. |
| P2 | `liucast/crates/hw-probe/src/lib.rs:568` | `gpu_backends` | HAL/captura | Construir una vez el registro de backends por probe. |
| P2 | `liucast/crates/widget/src/lib.rs:566` | `EventBus::publish` | ring-buffer / zero-copy | `Arc`, cursores por suscriptor y ring lock-free para chat. |
| P2 | `liucast/crates/widget/src/lib.rs:872` | `snap_rect` | SIMD / índice espacial | Índice espacial y guías precalculadas con muchos widgets. |
| P1 | `liucast/crates/replay/src/lib.rs:117` | `PacketRingBuffer::push` | ring-buffer / zero-copy | Ring SPSC preasignado de `Arc<[u8]>` o segmentos mmap. |

## 4.3 Hot paths del handoff sin marcador literal

Estos elementos son deuda real aunque el conteo anterior no los incluya:

| Origen | Archivo / símbolo | Categoría | Motivo |
|---|---|---|---|
| `HANDOFF_OPT.md` | `liucast/crates/codec/src/bitstream.rs` — `split_annex_b`, `escape_rbsp`, `unescape_rbsp` y conversiones Annex-B | SIMD / zero-copy | Búsqueda de start codes y copias por frame. |
| `HANDOFF_OPT.md` | `liucast/crates/net` / `transport` — RTMPS | TLS/cifrado | Falta TLS completo; es funcionalidad, no solo optimización. Debe ser Rust/Blood, sin dependencias C. |
| `HANDOFF_OPT.md` | SRT/WHIP | I/O / TLS/cifrado | Faltan sesiones, recuperación, ICE, DTLS y SRTP. |

**Prerrequisito para la fase de optimización:** primero captura y encoding
comprimido reales. Optimizar el generador sintético o el escalador no demuestra
el objetivo de producto; después se debe medir con una carga 1080p60 sostenida
y conservar fallback portable x86_64/aarch64.

---

# 5. Bitácora de fases y prompts del proyecto

## 5.1 Fuentes y límites de la reconstrucción

No hay `.git` ni changelog. La cronología siguiente es **lógica**, basada en
`docs/`, README, comentarios y `HANDOFF_OPT.md`; no inventa hashes, autores ni
fechas de commits. Los prompts originales no están archivados como archivos:
las plantillas de 5.4 son reconstrucciones operativas para continuar el trabajo.

## 5.2 Fases detectadas

| Orden | Fase | Evidencia | Estado que puede afirmarse |
|---|---|---|---|
| 0 | Sonda Blood/Rust y frontera ABI | `docs/blood-rust-boundary.md`, `blood/probe`, `crates/blood` | Funcional en Linux x64; toolchain 0.0.23; cross solo check/loader/stub. |
| 1 | Captura real y MKV en el prototipo | `docs/phase1.md` | Histórico GStreamer/GTK: portal/PipeWire, H.264/AAC y pruebas reales descritas. No transferible al workspace portable. |
| 2 | GPU y encoders verificados en el prototipo | `docs/phase2.md` | Histórico: VA-API/x264 pasaron un encode de prueba. El portable solo detecta; no repite esa prueba. |
| 3 | RTMP/RTMPS manual + grabación simultánea en el prototipo | `docs/phase3.md` | Histórico: keyring, RTMP local y aislamiento de fallos. El portable tiene RTMP de protocolo y multistream, pero no RTMPS ni ingest real. |
| 4 | Base portable Blood/Rust/Assembly, HAL y matriz | Workspace, `xtask`, `HANDOFF_OPT.md` | Funcional: base de 25 crates en la fecha de auditoría (hoy 30), 4 targets check/clippy, sin dependencias externas. |
| 5 | Expansión de códecs, contenedores, transporte y multistream | `codec`, `container`, `transport`, `stream`, `auth`, `control` | Headers/muxers/contratos y rutas de referencia funcionales; medios comprimidos, TLS y red real pendientes. |
| 6 | Hardware, plataformas, widgets y replay | `hw-probe`, `platform`, `widget`, `replay`, integración `control`/`app` | Detección/caché/planes/headless/mock/replay funcionales; sesiones nativas y conectores vivos pendientes. |
| 7 | Contenedores tolerantes a cortes (fMP4 por keyframes, MKV streaming) | `mkv/src/lib.rs`, `container/src/fmp4.rs`, `container/tests/ffprobe_tolerance.rs` | MKV unknown-size con clusters inmediatos y parser truncado; fMP4 con `flush_fragment`/`parse_fmp4` alineado a keyframes y truncamiento verificado con `ffprobe`; `xtask verify` + `matrix` 4/4 verdes. |

## 5.3 Estado de las fases de producto

| Fase de producto | Estado portable actual |
|---|---|
| 1. Grabar pantalla y audio a MKV | Solo sintético/RAW-PCM end-to-end. Captura real y compresión pendientes. |
| 2. Detectar GPU/encoders y validar fallback | Detección, estados y fallback entre backends `Live` implementados; solo software RAW/PCM está live. No hay encode probe real. |
| 3. RTMP/RTMPS + grabación simultánea | RTMP de protocolo, colas y multistream con sinks de prueba; sin RTMPS, ingest externo ni medios comprimidos reales. |
| 4. OAuth YouTube/Twitch | PKCE/loopback/HTTP local y llavero; HTTPS producción bloqueado por TLS. |
| 5. Escenas y widgets arrastrables | Escenas/control y layouts headless funcionales; renderer/puntero nativo pendientes. |
| 6. Chat, alertas y donaciones | Bus y mock funcionales; conectores reales no implementados. TikTok requiere aprobación. |

Los hitos recientes H1/H2/H3 se reflejan así: **H1** aporta `hw-probe` y
perfiles, pero no grabación nativa; **H2** aporta multistream/reconexión en
pruebas, pero no transporte multimedia real extremo a extremo; **H3** aporta
widgets headless/mock, pero no UI nativa ni chat en vivo.

## 5.4 Prompts de continuidad (plantillas)

### A. Fase de base y portabilidad — Blood/Rust/Assembly

```text
Actúa como ingeniero principal de sistemas sobre el workspace <repo>/liucast.
Antes de editar, inspecciona Cargo.toml, todos los crates, blood/, xtask,
docs y HANDOFF_OPT.md. Presenta un plan breve y espera aprobación.

Restricciones:
- Solo Blood 0.0.23, Rust y Assembly; sin dependencias externas ni C/C++/
  GStreamer/GTK/Python/JS dentro del workspace.
- No reescribas módulos sanos ni introduzcas Assembly sin una medición.
- Mantén separadas la lógica portable, la HAL y la FFI.
- Linux x64, Linux ARM64, Windows x64 y Windows ARM64 deben compilar con
  cargo check y clippy -D warnings.

Trabajo:
1. Mapear módulos, dependencias, ABI y código de plataforma.
2. Implementar únicamente la base ausente, con tests unitarios/integración.
3. En Blood, mantener la ABI de slices/puntero+longitud, traps y registro de
   hilos; no enviar frames, audio ni secretos por FFI.
4. Marcar candidatos con // TODO(opt-hw): sin microoptimizar.
5. Ejecutar cargo run -p xtask -- verify y cargo run -p xtask -- matrix.
6. Actualizar HANDOFF_OPT.md distinguiendo runtime ejecutado, cross-check,
   stub y contrato.

Entrega: cambios pequeños, comandos de verificación y riesgos restantes.
```

### B. Expansión de códecs, encoders, contenedores y transporte

```text
Continúa sobre <repo>/liucast sin reintroducir dependencias externas.
Reutiliza codec, encoder, container, mkv, capture, stream, transport, auth,
control y media. Inspecciona primero sus contratos y tests.

Objetivo:
- Completar H.264/H.265/AV1/VP9 y AAC-LC/Opus/FLAC/PCM en headers,
  paquetización y MKV/FLV/fMP4.
- Mantener un registro de backends con estados Live, Detected, Contract y
  Unavailable, fallback solo hacia backends Live y selección explícita.
- Añadir/validar multistream 16:9 + 9:16, PTS/DTS, backpressure por salida,
  reconexión y métricas.
- Mantener RTMP; RTMPS exige TLS real. SRT/WHIP deben seguir marcados como
  contrato hasta implementar sus sesiones y medios.
- OAuth: PKCE/state/loopback/SecretStore; no afirmar producción sin HTTPS.

Reglas de honestidad:
- Un header generado no es un encoder.
- Una DLL/librería detectada no es una sesión funcional.
- Un contrato HTTP local no es OAuth de producción.
- No generar streams comprimidos falsos ni caer de RTMPS a TCP plano.

Pruebas mínimas:
- selección/fallback de codecs y backends;
- muxing MKV/FLV/fMP4;
- dos salidas simultáneas con lienzos independientes;
- salida lenta que no bloquea otra y reconexión;
- verify y matrix 4/4 PASS.

Actualiza HANDOFF_OPT.md con end-to-end real, detectado, contrato y pendiente.
```

### C. Auditoría/handoff para optimización de hardware

```text
Actúa como auditor de rendimiento y arquitecto de handoff para liucast.
No optimices ni cambies comportamiento sin una línea base reproducible.

Primero cierra o delimita las funcionalidades que hacen medible el sistema:
1. captura real PipeWire/xdg-desktop-portal y audio;
2. encoder real VA-API/NVENC/AMF/QSV o software, con encode probe;
3. TLS Rust/Blood para RTMPS y OAuth HTTPS;
4. prueba 1080p60 sostenida con métricas de latencia, drops y deriva A/V.

Después perfila y prioriza los 43 TODO(opt-hw) actuales:
- SIMD x86_64 AVX2/SSE2 y ARM64 NEON, siempre con fallback portable;
- zero-copy DMA-BUF/D3D11 y eliminación de clones por salida;
- ring buffers SPSC para audio, multistream, replay y eventos;
- TLS/cifrado con AES-NI/ARMv8 Crypto Extensions cuando proceda;
- FFI/ABI y batching Blood/Rust;
- HAL/captura, timers monotónicos y sincronización.

Reglas:
- medir antes/después, registrar CPU, memoria, copias y percentiles;
- mantener tests funcionales y matrix 4/4 con -D warnings;
- no introducir librerías C ni Assembly sin encapsulación y fallback;
- actualizar HANDOFF_OPT.md con archivo, símbolo, prioridad, benchmark y
  riesgos, distinguiendo marcadores literales de hot paths inferidos.
```

### D. Fase de re-escaneo de contexto

```text
Actúa como auditor técnico y de documentación sobre <repo>/liucast.
No modifiques código fuente, HANDOFF_OPT.md, xtask verify ni xtask matrix.
Genera únicamente <repo>/PROJECT_CONTEXT_AND_PROMPTS.md.

Inspecciona todos los Cargo.toml, fuentes Blood 0.0.23/Rust/Assembly,
xtask, scripts, docs, README, HANDOFF_OPT.md y, si existe, historial git.
Excluye target y trata legacy solo como referencia breve.

Contrasta cada afirmación con archivos o salidas:
- funcional end-to-end;
- detectado sin sesión real;
- contrato sin medios;
- no implementado.
No inventes rutas, tests, commits ni estados.

El informe debe incluir:
1. resumen ejecutivo y plataformas;
2. tabla de módulos con lenguaje, responsabilidad, FFI/ABI y dependencias;
3. comandos exactos, conteos y límites de verify/matrix/llavero;
4. todos los TODO(opt-hw) literales, con archivo, símbolo, categoría y
   prioridad, separando los hot paths que solo aparecen en documentación;
5. bitácora de fases y estas cuatro plantillas de continuidad;
6. riesgos y checklist de arranque en menos de dos minutos.

Al terminar, informa solo de la ruta, archivos/módulos indexados y conteo de
TODO(opt-hw) literales.
```

---

# 6. Riesgos, deuda técnica y checklist de arranque rápido

## 6.1 Riesgos prioritarios

| Prioridad | Riesgo / deuda | Impacto y acción recomendada |
|---|---|---|
| P0 | No hay encoder comprimido real ni captura nativa. | El producto no puede cumplir todavía grabación/streaming real. Implementar sesiones antes de optimizar o prometer 1080p60. |
| P0 | TLS ausente. | RTMPS y OAuth HTTPS quedan bloqueados. Implementar TLS interno con validación de certificados, pruebas y revisión de seguridad. |
| P0 | Sincronización A/V no validada. | No hay resampleo, compensación de deriva ni reloj común probado. Añadir timestamps monotónicos, métricas y prueba de una hora. |
| P0 | Captura/encoder `Detected` puede confundirse con `Live`. | Mantener estados y errores explícitos; nunca degradar a un stream falso. |
| P1 | Multistream trabaja con paquetes ya codificados. | FPS/bitrate por salida son configuración; no hay conversión de FPS ni audio por salida. |
| P1 | Backpressure solo `DropNewest`. | Una salida lenta no bloquea otra, pero no hay recuperación de GOP/keyframes ni `DropOldest`. |
| P1 | RTMP no validado contra ingest. | Faltan validación completa de `_result`/`onStatus`, credenciales reales y pruebas de red. |
| P1 | MKV buffering y metadatos incompletos. | `MkvMuxer` acumula clusters; faltan Duration/Cues/SeekHead e índices. Riesgo de memoria en grabaciones largas. |
| P1 | `PacketRecorder::drop` ignora errores de finalización. | La ruta de control/UI debe llamar `finish()` y propagar el resultado. |
| P1 | Replay solo en memoria y copia payloads. | Límite de 64 MiB por defecto; sin spool a disco ni reparación de GOP. |
| P1 | Blood cross no ejecutado. | ARM64 usa stub en la matriz; Windows compila y valida la DLL con `xtask windows-dll` (6 exportaciones/Machine vía parser PE). Validar DLL/staticlib en runners nativos. |
| P1 | Windows Credential Manager no ejecutado. | Revisar ABI `CredentialW`, tamaño/alineación y comportamiento real. |
| P1 | Secretos `String` sin zeroización. | Ocultos en `Debug` y guardados en llavero, pero sin borrado seguro ni protección de páginas. |
| P2 | Documentación con comandos/estados desiguales. | Usar el comando de llavero de este informe; no tomar docs históricas como estado portable. |
| P2 | `legacy/` referenciado pero ausente. | No se puede reauditar ni reutilizar código legado en este árbol; mantenerlo fuera si reaparece. |
| P2 | Sin Git ni changelog. | No hay trazabilidad de commits. Registrar versión, fecha, comandos y resultados en cada handoff. |
| P2 | Widgets/event bus headless. | El bus clona por suscriptor y snap recorre widgets; no hay UI nativa ni conectores vivos. |
| P2 | FLV limitado a H.264/AAC. | No etiquetar Opus/FLAC/H.265/AV1 como FLV estándar; usar MKV/fMP4 según corresponda. |

## 6.2 Checklist para retomar en menos de 2 minutos

Orientado a un `target/` ya construido; una compilación fría puede tardar más.

- [ ] **0:00–0:20 — Ubicarse y leer el estado correcto**

  ```sh
  cd "/home/marcy/Desktop/streamlabs linux blood/liucast"
  export PATH="$HOME/.blood/bin:$PATH"
  ```

  Leer las secciones 1, 3 y 6 de este documento y `../HANDOFF_OPT.md`.
  No usar `docs/phase1.md`–`phase3.md` como estado actual.

- [ ] **0:20–1:00 — Verificación incremental**

  ```sh
  cargo run -q -p xtask -- verify
  ```

  Debe terminar en `verify: all checks passed`.

- [ ] **1:00–1:20 — Matriz si se tocaron `cfg`, FFI o dependencias**

  ```sh
  cargo run -q -p xtask -- matrix
  ```

  Debe informar `4 of 4 targets checked`.

- [ ] **1:20–1:40 — Smoke funcional sin hardware ni red**

  ```sh
  cargo run -q -p liucast-app -- self-test
  cargo run -q -p liucast-app -- hw-probe --refresh --json
  cargo run -q -p liucast-app -- widget mock
  cargo run -q -p liucast-app -- replay test --output /tmp/liucast-replay.mkv
  ```

  `hw-probe` puede variar según el host; sus perfiles siguen `Unverified`.

- [ ] **1:40–2:00 — Elegir una sola tarea vertical**

  Prioridad recomendada: captura real → encode real → MKV/RTMP con medios →
  TLS/RTMPS/OAuth HTTPS → UI nativa/conectores. Para cada cambio: test pequeño,
  comando de verificación, estado honesto y actualización del handoff.

### Comandos útiles de diagnóstico

```sh
# Capacidades y estados declarados por el propio binario
cargo run -q -p liucast-app -- probe
cargo run -q -p liucast-app -- codecs
cargo run -q -p liucast-app -- encoders
cargo run -q -p liucast-app -- capture
cargo run -q -p liucast-app -- transports
cargo run -q -p liucast-app -- platforms

# Plan offline; no conecta al ingest
cargo run -q -p liucast-app -- platform plan \
  --platform twitch --stream-key DEMO_KEY --vertical

# Grabación sintética permitida
cargo run -q -p liucast-app -- record --synthetic \
  --output /tmp/liucast.mkv --container mkv \
  --video-codec raw --audio-codec pcm \
  --width 64 --height 36 --fps 10 --duration-ms 1000

# Llavero real (requiere sesión desbloqueada)
cargo test -p liucast-secrets -- --ignored --test-threads=1
```

Seleccionar `--video-codec h264`, `h265`, `av1` o `vp9` sin un backend
comprimido `Live` debe fallar. Ese fallo es el comportamiento correcto: no hay
todavía una ruta comprimida real que ejecutar.

---

## Índice mínimo para una sesión nueva

1. **Estado y límites:** secciones 1 y 3 de este archivo.
2. **Dónde cambiar algo:** sección 2 y `Cargo.toml` del crate correspondiente.
3. **Qué optimizar y qué no:** sección 4; medir antes de Assembly/SIMD.
4. **Cómo continuar por prompts:** sección 5.4.
5. **Qué riesgo no repetir:** sección 6.
6. **Detalle de handoff previo:** `HANDOFF_OPT.md`.
7. **Contrato ABI:** `liucast/docs/blood-rust-boundary.md`.
8. **Veredad ejecutable:** `cargo run -p xtask -- verify` y
   `cargo run -p xtask -- matrix`.