# Migración B — vídeo, audio, streaming y detección

Fecha: 2027-01-01. Worktree `wt-mig-b-media`, rama `mig-b-media`.
No se tocó `/home/marcy/Desktop/liucast test/liucast` ni worktrees hermanos.
No hubo push, no se abrió `.ok`, no se imprimieron secretos y no se emitió a
plataformas reales.

## Estado

- **Hecho y probado:** `top_level_boxes` usa `liucast_blood::mp4_box` y conserva
  el contrato histórico (tamaño 0 o `< 8` detiene el recorrido).
- **Hecho y probado:** kernels Blood nuevos en `blood/engine/` con tests
  propios. Aún no están en la ABI de producción: el despacho vive en
  `blood/probe/**` y los wrappers en `crates/blood`, ambos fuera de este
  encargo.
- **Hecho y probado:** tests de congelación de cabecera FLV, escaneo ISO BMFF
  y backoff de reconexión.
- **Sin probar:** Windows/ARM64 en ejecución; kernels Blood nuevos detrás de
  la ABI C (falta cableado del coordinador).
- **Pendiente:** ABI v44–v50, `Cargo.toml` de crates sin `liucast-blood`,
  `build.rs` `rerun-if-changed` de los `.blood` nuevos, y retirar Rust solo
  cuando Blood coincida en comportamiento y rendimiento.

## Línea base y recuento

| Momento | Rust | Blood | Blood % |
|---|---:|---:|---:|
| Baseline del encargo | 76.251 | 2.460 | 3,125357 % |
| Tras esta entrega | 76.252 | 2.662 | 3,373292 % |

`cargo run -p xtask -- loc`. El aumento de Blood son kernels aún no cableados;
no se retiró el Rust de producción correspondiente. No se inflaron líneas a
propósito: cada archivo nuevo cubre una decisión pura distinta.

## Módulos ya en Blood antes de esta rama

Estos crates ya llaman wrappers existentes:

- `crates/mkv`: EBML v14–v22, v24.
- `crates/container` fMP4: ISO BMFF v25–v30.
- `crates/replay`: `replay_start` (ABI v7, vive en `dag.blood`, propiedad de A).
- `crates/widget`: tema, perfil, eventos, métricas.

Pacing de vídeo (`liucast_blood_video_pacing_v1`) lo usa la app, no este crate.

## Migrado en esta entrega

- `crates/container/src/lib.rs`: `top_level_boxes` deja el parseo manual de
  cabeceras de 8 bytes y reutiliza el export ISO BMFF ya existente. El
  escáner público sigue parando ante tamaño 0, tamaño `< 8` y cajas
  truncadas, igual que el test de congelación.

## Blood escrito, pendiente de ABI

Los tests `blood test engine` ejecutan estos kernels. Rust de producción
sigue siendo la ruta viva.

| Archivo | Decisión pura | ABI pedida |
|---|---|---|
| `blood/engine/flv.blood` | cabecera FLV y tag de 11 bytes | v44 / v45 |
| `blood/engine/scale.blood` | `plan_scale` fill/fit/stretch | v46 |
| `blood/engine/stream.blood` | backoff de reconexión en ms | v47 |
| `blood/engine/detect.blood` | índices de GPU composición/encoder | v48 |
| `blood/engine/adts.blood` | sync, longitud de cabecera y frame ADTS | v49 |
| `blood/engine/rtmp.blood` | longitud del basic header de chunk | v50 |

Pedido al coordinador:

1. Despachar v44–v50 en `blood/probe/probe.blood` y `blood/probe-win/probe.blood`.
2. Añadir wrappers en `crates/blood` (este encargo no puede editarlos).
3. Añadir `liucast-blood` a `crates/video`, `audio`, `codec`, `encoder`,
   `capture`, `stream`, `rtmp`, `media`, `hw-probe` y `control` si se cablean.
4. `cargo:rerun-if-changed` de los `.blood` nuevos en `crates/blood/build.rs`.
5. No hace falta un export nuevo para `top_level_boxes`: reutiliza v25.

Hasta entonces no se elimina el Rust equivalente.

## Dejado en Rust / FFI

| Superficie | Motivo |
|---|---|
| Captura PipeWire/ALSA/DRM/DXGI/WASAPI/D-Bus | FFI de sistema; archivos congelados |
| `crates/encoder/src/vaapi.rs` | `dlopen`/libva; solo lógica pura alrededor sería migrable |
| `crates/encoder/src/native.rs` | `dlopen`/`dlsym` y existencia de `/dev/dri` |
| Sockets y TLS (`crates/net`, RTMP/RTMPS/SRT/WHIP) | transporte; sin deps nuevas |
| Kernels de píxeles SIMD (scale/blend/NV12/LUT/key) | hot path; Blood shade está acotado a 65.536 píxeles y no sustituye 1080p |
| Mix/DSP/resample de audio | buffers por muestra; la ABI de UI/planificación no cruza audio |
| AAC MDCT y tablas | hot path numérico |
| AMF0 con `f64` y strings | se puede hacer en Blood, pero hoy no hay ABI ni crate Blood en `rtmp` |
| URL RTMP y stream keys | secretos; no cruzan a Blood |
| JSON de widgets/hw-probe | `crates/encoding` es de Migración A |
| Layout de widgets en `f64` | Blood admite `f64`, pero no hay ABI ni ventaja frente al layout actual |
| Sysfs de `hw-probe` | lectura de sistema; Blood engine tiene `caps: []` |
| Escritura fMP4 `moof`/`trun` por fragmento | camino de packetización; el límite documentado evita llamadas Blood por frame |
| `mkv` `read_float` de Duration | Blood puede `f64`; falta ABI. El parseo EBML entero ya está en Blood |

Contraejemplo mínimo de FFI en Blood: un paquete con `caps: []` puede declarar
`extern service`, pero la llamada exige `needs { ... }` y capacidades FFI. El
engine actual declara `caps: []` y no debe hospedar `dlopen`, PipeWire, VA-API
ni sockets.

Contraejemplo de píxeles: `liucast_dag.shade` rechaza más de 65.536 píxeles.
Un frame 1920×1080 tiene 2.073.600. El kernel SIMD de Rust permanece.

## Pruebas

**Probado**

- `BLOOD_TOOLCHAIN=0.0.23 blood test/check/lint engine`: 41 tests, 0 fallos,
  0 hallazgos de lint.
- Tests de crates propios (video, audio, codec, encoder, capture, stream,
  rtmp, media, mkv, container, replay, hw-probe, widget, control, transport):
  todos pasan; 1 ignorada preexistente en capture y 1 en transport.
- Congelación: cabecera FLV `FLV` + flags `0x05`, tag AVC, `top_level_boxes`,
  `delay_for`.

**Sin probar**

- Ejecución Windows y ARM64.
- Cableado real de v44–v50 (no hay wrappers).

**Pendiente**

- Comparar Blood vs Rust en el binario cuando exista ABI.
- Medir pacing/mix/encode/packetización: no se cambiaron esos hot paths.

Rendimiento: `top_level_boxes` no está en el camino por frame. Pacing, mix,
setup de encode y packetización de producción no se tocaron.

## Bugs

`ChromaKeyConfig::parse_hex_color` medía `str::len()` en bytes y cortaba
`[0..2]`, `[2..4]`, `[4..6]`. Entradas UTF-8 de 6 bytes (`€€`, `a©aaa`)
caían a mitad de carácter y panicaban. `#€€aa` ya devolvía `None` por
longitud 8, pero el test de QA también exige que no panique.

Arreglo: `trimmed.get(0..2)` / `get(2..4)` / `get(4..6)`. Un corte fuera
de frontera UTF-8 devuelve `None`. El CLI `--chroma-key` (crate `app`, no
editado) convierte `None` en error de uso.

**Probado**

- `cargo test --locked -p liucast-video --offline`: 94 unitarios +
  `parse_hex_color_rejects_utf8_without_panicking`. El test existente
  `hex_color_parsing_round_trips` sigue igual.
- `liucast record-live --video-source synthetic --audio-capture synthetic
  --duration-ms 200 --chroma-key` con `€€`, `a©aaa` y `#€€aa`: sale 1,
  mensaje `--chroma-key must be green, blue or #RRGGBB`. Ya no sale 101.

El commit de bugfix queda separado de los de migración.

## Archivos editados

- `crates/container/src/lib.rs`
- `crates/container/src/flv.rs` (solo tests)
- `crates/stream/src/lib.rs` (solo tests)
- `crates/video/src/key.rs` (solo `parse_hex_color`; el snapshot luma-key
  sucio se conservó sin commitear)
- `crates/video/tests/parse_hex_color_utf8.rs` (test de QA)
- `blood/engine/flv.blood` (nuevo)
- `blood/engine/scale.blood` (nuevo)
- `blood/engine/stream.blood` (nuevo)
- `blood/engine/detect.blood` (nuevo)
- `blood/engine/adts.blood` (nuevo)
- `blood/engine/rtmp.blood` (nuevo)
- `PROGRESO-mig-b-media.md` (nuevo)

No se editó `PROGRESO.md`, UI, `crates/blood`, `Cargo.toml`, probe ni
`dag.blood`. El snapshot sucio de UI/core se conservó.

## Commits locales

1. `c36b429` `test(media): freeze FLV headers, ISO BMFF scans, and reconnect backoff`
2. `2a1140f` `feat(media): scan ISO BMFF boxes through Blood and add engine kernels`
3. `5b75c2e` `docs(media): record Migration B commit hashes in the progress log`
4. `022819e` `fix(video): reject UTF-8 chroma-key hex without panicking`
