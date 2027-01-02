# QA módulos — snapshot pre-migración

Fecha: 2027-01-01. Worktree: `/home/marcy/Desktop/liucast test/wt-qa-modulos`. Rama: `qa-modulos`.

Este corte es el snapshot previo a las migraciones A (`graph`/`core`/`encoding`) y B (media). No se tocó producción. No hubo push, merge, `.ok`, secretos ni emisión a plataformas reales. No se analizaron imágenes ni frames: solo logs, hashes, metadatos ffprobe, recuento de paquetes y códigos de salida.

## Entorno

- Host: Linux x86_64.
- Blood por defecto en el host: **0.0.30** (`~/.blood/default`).
- Pin del workspace: **0.0.23**.
- Todas las pruebas de crates y CLI de esta pasada usaron `BLOOD_TOOLCHAIN=0.0.23`.
- Baseline declarado: Rust 76251, Blood 2460, 3.125357 %. `cargo check --workspace --all-targets --locked` pasa **solo** con el pin 0.0.23.

## Probado

### Compilación

| Comando | Resultado |
|---|---|
| `cargo check --workspace --all-targets --locked` (Blood por defecto 0.0.30) | **Falla.** El pin 0.0.23 es más antiguo que el mínimo 0.0.30. Log: `qa/logs/cargo-check-workspace.txt`, `qa/logs/cargo-check-default-blood.txt` |
| `BLOOD_TOOLCHAIN=0.0.23 cargo check --workspace --all-targets --locked` | **Pasa.** Logs: `qa/logs/cargo-check-workspace-023.txt`, `qa/logs/cargo-check-workspace-023-restore.txt` |

### Unit/integration existentes (`--test-threads=1`)

`BLOOD_TOOLCHAIN=0.0.23 cargo test --locked --no-fail-fast -p … -- --test-threads=1`

| Crate | Pasan | Fallan | Ignoradas |
|---|---:|---:|---:|
| liucast-graph | 45 | 0 | 0 |
| liucast-core | 4 | 0 | 0 |
| liucast-encoding | 6 | 0 | 0 |
| liucast-video | 94 | 0 | 0 |
| liucast-audio | 25 | 0 | 0 |
| liucast-stream | 13 | 0 | 0 |
| liucast-hw-probe | 7 | 0 | 0 |
| liucast-sys | 5 | 0 | 0 |
| liucast-capture | 13 | 0 | 1 |
| liucast-codec | 35 | 0 | 0 |
| liucast-encoder | 26 | 0 | 4 |
| liucast-media | 8 | 0 | 0 |
| liucast-mkv | 16 | 0 | 0 |
| liucast-container | 21 | 0 | 0 |
| liucast-replay | 4 | 0 | 0 |
| liucast-transport | 18 | 0 | 1 |
| liucast-rtmp | 26 | 0 | 0 |
| liucast-widget | 11 | 0 | 0 |
| liucast-control | 16 | 0 | 0 |
| liucast-app lib | 109 | 0 | 1 |
| liucast-app `reconnect_mkv` | 1 | 0 | 0 |

Logs: `qa/logs/cargo-test-modules.txt`, `qa/logs/cargo-test-app.txt`.

Las ignoradas preexistentes no se ejecutaron (VA-API HEVC/AV1, portal, RTMP VA-API).

### CLI local / loopback

Binario debug salvo donde se indica release. Logs: `qa/logs/cli-paths.txt`, `qa/logs/cli-record-live.txt`, `qa/logs/cli-release-paths.txt`.

| Comando | Resultado |
|---|---|
| `liucast self-test --output …` | Pasa: 2 tracks, 8 blocks, 20844 bytes. SHA-256 debug `f266f769…`, release `7962103f…` |
| `liucast runtime-test` | Pasa (Blood + MKV sintético) |
| `liucast probe` | Pasa: Blood `tsacuil`, dos GPU AMD |
| `liucast graph list-presets` / `preset` / `validate` / `migrate` | Pasan los tres presets y la migración v1→lcg |
| `liucast video-smoke` | Pasa: backend avx2, checksums `4b4365b5be8e9de2` / `ec810a7a394b217a` |
| `liucast record --synthetic --duration-ms 500` | Pasa: 143077 bytes, 5 paquetes de vídeo raw, 25 PCM |
| `liucast record --synthetic --video-codec h264` | Falla de forma explícita: no hay backend vivo (esperado) |
| `liucast capture` / `encoders` | Detectan PipeWire, portal, DRM, ALSA, VA-API H.264+H.265 |
| `liucast replay test` | Pasa: 16 packets, 2442 bytes |
| `record-live` sintético 1 s debug | Termina ok, pero **18** paquetes de vídeo / fps_effective 15.93 (build debug) |
| `record-live` sintético 1 s **release** | Pasa: 32 paquetes vídeo, 50 AAC, fps_effective 30.62, 640x360 H.264+AAC |
| `record-live` dual sintético release | Pasa: 31/31 paquetes, landscape 640x360 y portrait 360x640 |
| `vaapi-smoke` release H.264 | Pasa: 60 packets, last pts 1.966 s, SHA-256 `ef90d073…`. `mkv_duration_ms=0` es el segmento streaming documentado |
| `gpu-recovery-test /dev/dri/renderD128 /dev/dri/renderD129` | Pasa: error inyectado, failover VA-API, 91 vídeo + 152 PCM |

ffprobe: `qa/logs/ffprobe-packets.txt`, `qa/logs/ffprobe-release.txt`, `qa/logs/ffprobe-pts.txt`.

### Reconexión

`destination_drop_reconnects_with_backoff_while_other_outputs_and_mkv_stay_active` **pasa**. `ReconnectPolicy::delay_for` 100 ms / 200 ms / tope 5 s coincide con lo esperado.

## Bugs encontrados

### 1. Pánico UTF-8 en chroma key — `mig-b-media`

- crate/module: `crates/video` (`ChromaKeyConfig::parse_hex_color`)
- reproducción:

```bash
cargo run -q -p liucast-app -- record-live --video-source synthetic --audio-capture synthetic --duration-ms 200 --chroma-key '€€'
cargo test --offline --manifest-path qa/Cargo.toml --test video_edges parse_hex_color_rejects_utf8_without_panicking
```

- esperado: `None` / error de uso, sin pánico
- actual: pánico en `crates/video/src/key.rs:92` (`€` / `©`), exit 101. Log: `qa/logs/cli-chroma-panic.txt`
- handoff: `qa/handoff/mig-b-media/video_parse_hex_color_utf8.rs`

### 2. JSON acepta overflow no finito — `mig-a-pura`

- crate/module: `crates/encoding` (`parse_json`)
- reproducción: `parse_json("1e999")` vía `qa-probe` o `qa/tests/encoding_edges.rs`
- esperado: error
- actual: `Ok(Number(inf))`
- handoff: `qa/handoff/mig-a-pura/encoding_json_rejects_nonfinite.rs`

### 3. Base64 acepta bits de padding no canónicos — `mig-a-pura`

- crate/module: `crates/encoding` (`base64_decode`)
- reproducción: `base64_decode("Zh==")`
- esperado: error (RFC 4648, bits residuales a cero)
- actual: `Ok([102])`, igual que `Zg==`
- handoff: `qa/handoff/mig-a-pura/encoding_base64_rejects_nonzero_pad.rs`

### 4. `StreamTarget` acepta `rtmp://` sin host — `mig-a-pura`

- crate/module: `crates/core`
- reproducción: `StreamTarget { server_url: "rtmp://", credential_id: "local", … }.validate()`
- esperado: `InvalidUrl`
- actual: `Ok(Rtmp)`
- handoff: `qa/handoff/mig-a-pura/core_stream_target_rejects_empty_host.rs`

### 5. `Rect::clamp_to` propaga NaN — `mig-a-pura`

- crate/module: `crates/core`
- reproducción: `Rect::new(NAN, 0.0, 10.0, 10.0).clamp_to(…)`
- esperado: coordenadas finitas o rechazo documentado
- actual: `x` sigue NaN
- handoff: `qa/handoff/mig-a-pura/core_rect_nan_clamp.rs`

### 6. `graph validate` acepta coordenadas fuera de rango — `mig-a-pura`

- crate/module: `crates/graph` (`json_i32` recorta a `i32`, luego `clamp_x`)
- reproducción:

```bash
liucast graph validate qa/logs/cli/overflow-x.lcg
```

- esperado: rechazo de `x=1e20`
- actual: `grafo OK`; el nodo queda en `x=492`
- handoff: `qa/handoff/mig-a-pura/graph_rejects_out_of_range_coords.rs`

### 7. Blood por defecto 0.0.30 rechaza el pin 0.0.23 — `coordinator`

- crate/module: `crates/blood`, `blood/workspace.blood`
- reproducción:

```bash
unset BLOOD_TOOLCHAIN
cargo clean -p liucast-blood --locked
cargo check -p liucast-blood --locked
```

- esperado: build con el pin del workspace
- actual: el compilador Blood 0.0.30 exige pin ≥ 0.0.30
- workaround de esta pasada: `BLOOD_TOOLCHAIN=0.0.23`
- handoff: `qa/handoff/coordinator/repro-blood-default-toolchain.sh`

## Tests QA (fallan a propósito en este snapshot)

```bash
BLOOD_TOOLCHAIN=0.0.23 cargo test --offline --manifest-path qa/Cargo.toml --tests --no-fail-fast -- --test-threads=1
```

Resultado: 1 pasa (`parse_hex_color_still_accepts_ascii_hex`), 7 fallan. Log: `qa/logs/qa-handoff-tests.txt`.

## Sin probar

- Windows x64/ARM64 y Linux ARM64 en runtime
- Captura física PipeWire/portal/ALSA/DRM (solo detección y sintético)
- `record-live` 10 s por defecto, 1080p30 dual prolongado
- `--simulcast` / RTMPS (no se emitió; loopback RTMP de transport sí pasó en unit tests)
- Login OAuth real, llavero real, chat en vivo
- Tests ignorados de VA-API HEVC/AV1 y portal
- UI nativa / headless (fuera de alcance de módulos A/B; no se tocó diseño UI)
- `cargo fmt`, Clippy, `xtask verify` / `matrix`
- Soak, pérdida física de GPU (`--observe-device-error-ms`)

## Pendiente

- Dueños A/B/coordinator: copiar los tests de `qa/handoff/` y corregir producción
- Reejecutar esta batería sobre las ramas migradas y comparar hashes/conteos
- Confirmar si el bajón de fps de `record-live` debug (18 frames) debe seguir igual tras migrar

## Archivos de esta pasada

Solo `qa/` y `PROGRESO-qa-modulos.md`. El snapshot sucio del usuario se conservó.
