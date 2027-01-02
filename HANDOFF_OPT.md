## Estado vigente (2027-01-01)

Usar [PROGRESO.md](PROGRESO.md#estado-actual-y-siguientes-pasos) como punto de
partida. El árbol activo es `liucast/` en `hygiene/blood-030-conflicts`.
El shell operativo es Studio Lite 1:1 oscuro; `--blood-design` es una
maqueta funcional separada. Corte mínimo: motor intacto (`DropOldest` +
resync keyframe, VA-API H.264/H.265, Wayland/PipeWire, ALSA, `record-live`,
mux `avcC` H.264, bloqueo RAW, TLS 1.3 fail-closed, `try_lock` en RT),
ABI Blood v5/v11/v12/v13/v14 y `liucast diagnose`. Toolchain del corte
sano: 0.0.30 `#b47e811c`. Blood al 3,149 %; `probe-win` sin
`liucast_host_emit`. El **rediseño definitivo** queda pendiente: desde
cero, sin pixel art, tipografía pixelada ni estética retro.
Fuera de este corte: 50 % Blood, EMITIR a proveedores, mux HEVC en vivo,
SRT/WHIP, macOS y runtime Windows. La regresión de tema claro y el modal
«Primer uso» no están en el árbol activo. EMITIR local RTMPS, nodos
LUT/chroma/shader y runtime Blood cruzado quedan en el estado vigente de
PROGRESO. DRM master, Windows ARM64 y macOS siguen como límites externos
documentados.
Los datos, rutas y mediciones de las secciones siguientes corresponden a
fases históricas.

## 1. Árbol de módulos y estado funcional

```text
liucast/
├── .github/workflows/release.yml  verify + matrix + package en tags v*
├── crates/
│   ├── core/        Dominio no_std: escenas, fuentes, geometría y destinos.
│   ├── encoding/    Binario, LEB128, Base64, URL y JSON internos.
│   ├── codec/       H.264/H.265/AV1/VP9 y AAC/Opus/FLAC/PCM, headers y PTS/DTS.
│   ├── encoder/     Registro, negociación, fallback y VA-API H.264 real Linux.
│   ├── capture/     Captura real Linux (portal+PipeWire, PipeWire, DRM/KMS, ALSA), DXGI/WASAPI Windows y mezclador.
│   ├── audio/       Resampler con compensación de deriva y DSP (ganancia, soft limiter, noise gate, sidechain ducking), mixer y ring buffer.
│   ├── container/   Trait Muxer, FLV, fMP4 y adaptador MKV.
│   ├── graph/       Grafo DAG tipado (payloads fuertemente tipados VideoFrame/AudioPcm/WidgetOverlay/ControlSignal), conversiones explícitas declaradas (RGBA↔BGRA, RGBA/BGRA→NV12, PCM→MixBus, MixBus→PCM16), puertos opcionales con fallback, feedback explícito solo para ControlSignal, subgrafos compuestos con puertos/params publicados, plan degradado Live/Contract/Unavailable con cascada, validación, presets `16:9-twitch`/`dual-16x9-9x16`/`local-mkv-1min` (`Graph::preset`/`PRESETS`), archivo `.lcg` v2 (`LIUCAST-GRAPH 2`, migración JSON v1) con serialización determinista, compilación a plan por rama (`BranchPlan`/`Branch`, `BranchDropPolicy`), flags `[B][M][S]` por nodo y `GraphRunner` con métricas por nodo/rama, estado de caché y `new_carrying` para hot-swap sin perder métricas ni `seq`.
│   ├── log/         Trazas `LIOCAST_LOG`/`LIOCAST_LOG_FILE` y panic hook con flush inmediato.
│   ├── mkv/         Muxer/parser EBML/Matroska.
│   ├── stream/      Multistreaming, doble lienzo, colas, política RAW/sintético, reconexión y métricas.
│   ├── video/       Color BT.709/BT.2020 L/F, Bayer 4x4/8x8 + ruido, blend premultiplicado, crop/scale bilineal/bicúbico, NV12, SIMD AVX2/SSE4.1/NEON + fallback bit-exacto y composición determinista 16:9+9:16.
│   ├── transport/   RTMP/RTMPS (TLS), SRT y WHIP.
│   ├── auth/        OAuth/PKCE, SHA-256, SystemOAuthClient y tokens en llavero.
│   ├── control/     Perfiles, escenas, salidas, encoder, telemetría y perfiles HW; hot-swap atómico del grafo (`hot_swap_graph`/`apply_graph_edit`/`set_graph`/`toggle_node_*`) con rollback, métricas conservadas y streaming intacto.
│   ├── media/       Recorder sintético y PacketRecorder MKV/FLV/fMP4.
│   ├── hw-probe/    GPU/PCI/VRAM/enlace PCIe, caché y verificación real de perfiles.
│   ├── platform/    Validación/planificación de plataformas y credenciales.
│   ├── widget/      Layouts, snap/drag/resize, bus de eventos y mock offline.
│   ├── replay/      Ring buffer de paquetes y exportación de clips.
│   ├── hal/         Contratos OS/arch y sustitutos deterministas.
│   ├── sys/         Reloj, rutas, entorno, CPU y GPU del sistema.
│   ├── secrets/     Keyring Linux y Credential Manager Windows.
│   ├── net/         TCP, transporte en memoria y TLS 1.3 fail-closed en Rust puro.
│   ├── rtmp/        URL, AMF0, chunks y cliente RTMP/RTMPS interno.
│   ├── blood/       Runtime/ABI Blood↔Rust.
│   ├── ui-core/     Estado del estudio, snap 16:9/9:16, chrome conmutable, bus mock y módulos twitch/youtube/tiktok/rtmp/srt.
│   ├── ui/          Modelo/eventos UI, renderer software retro, interacción puntero/teclado, backend headless y ventanas X11/Win32 con fallback seguro.
│   ├── app/         CLI de hardware, VA-API smoke, preflight, OAuth, widgets, record y record-live.
│   └── xtask/       verify, matrix cuatro objetivos y package determinista.
├── blood/
│   ├── probe/       Sonda ABI, callbacks, hilos y traps (Linux staticlib).
│   ├── probe-win/   Sonda Windows sin callback importado (cdylib).
│   └── core/        Reglas puras Blood con tests y lint.
├── docs/            Frontera FFI, ARCHITECTURE_SPEC.md y documentación histórica.
├── web/             Sitio promocional estático (Vercel, dominio liucast.lol).
├── HANDOFF_OPT.md, PROJECT_CONTEXT_AND_PROMPTS.md, BITACORA_PROMPTS_Y_CAMBIOS.md, CHANGELOG.md
└── .github/workflows/release.yml  verify + matrix + package + gh release en tags v*
```

`legacy/` sigue fuera del workspace. No se añadieron dependencias externas de
Rust ni C/C++/GTK/GStreamer al workspace. Los únicos binarios/herramientas
externas son las APIs del sistema operativo y las herramientas de build
(`rustc/cargo`, Blood 0.0.30 y `cargo-xwin` para Windows cruzado). No hay
Assembly nuevo todavía: las candidatas están priorizadas en la sección 3.

`liucast capture` en Windows expone los backends DXGI Desktop Duplication y
WASAPI como `Live` (compilados para x64/ARM64) y WGC como `Detected`.

### Funcional end-to-end en esta fase

| Área | Estado real |
|---|---|
| Headers de códecs | **Funcional:** H.264 SPS/PPS/avcC, H.265 VPS/SPS/PPS/hvcC, AV1 sequence header/av1C, VP9 vpcC, AAC ASC/ADTS, OpusHead/OpusTags, FLAC STREAMINFO y PCM. |
| Paquetización | **Funcional:** Annex-B ↔ AVCC/HVCC, extracción ADTS, OBU, PTS/DTS, timebases y composition offsets. |
| Software/reference | **Live:** captura sintética RGBA/PCM, encoder software RAW/PCM y mezclador de audio. No comprime. |
| Captura vídeo Linux | **Live real:** `WaylandPortal` obtiene sesión `org.freedesktop.portal.ScreenCast` por D-Bus (`libdbus-1.so.3` dinámico), abre el fd PipeWire remoto y consume frames BGRx/RGBx (`libpipewire-0.3.so.0`). `PipeWire` directo captura un nodo id/nombre explícito. `DrmKms` implementa ioctl `GETRESOURCES`/`GETCRTC`/`GETFB2`/`PRIME_HANDLE_TO_FD` + mmap para framebuffer primario lineal 8-bit (requiere DRM master). Probado portal real 2560x1440 Bgra8. |
| Captura audio Linux | **Live real:** `Alsa` carga `libasound.so.2`, abre PCM `default` S16_LE, captura en hilo con `snd_pcm_readi`/`snd_pcm_recover` y publica en cola acotada; los buffers se empujan al `AudioMixer` interno y se codifican como PCM S16_LE. Probado 48 kHz estéreo en host. |
| Sincronización A/V | **Funcional:** PTS/DTS de vídeo y audio usan un timeline monótono común `1/1_000_000_000` derivado de `Instant` de captura; `record-live` validó offset inicial vídeo-audio `-6 ms` (≤ 1 frame) y timestamps MKV monótonos por pista. |
| Grafo en `record-live` | **Funcional:** el preset `local-mkv-1min` se compila con `--bypass-node N`, `--mute-node N` y `--solo-node N`; la rama 16:9 (nodo 4) es obligatoria (si queda inactiva, el pipeline falla con error del grafo) y la rama 9:16 (nodo 6, `TIKTOK 9:16` modelado como salida local) es opcional: si el plan la deja inactiva o falla en runtime (sesión VA-API, composición, broadcast o validación), se registra `9:16 lane degraded: …` y la grabación 16:9 continúa. Los paquetes de audio comparten pista en ambos MKV; el resultado final añade `; dual: …` o `; 9:16 fallo/omitido`. Cobertura: `pipeline_graph_gate_*`, `video_worker_degrades_portrait_lane_and_keeps_16x9_recording` y `parser_accepts_graph_node_flags_*`. |
| Plan de ramas y `GraphRunner` | **Funcional:** `Graph::compile_with_availability` devuelve `BranchPlan{branches, active_order, inactive, solo_nodes}` con `Branch{steps, active, reason, drop_policy: NeverDrop|DropOldestResyncKeyframe}`; `GraphRunner::{begin_frame, should_evaluate, note_evaluated, note_drop, metrics}` expone `GraphMetrics{nodes: Vec<NodeMetrics>, branches: Vec<BranchMetrics>, compiled_at_seq}` con `NodeDropCounters`, `CacheState` y estados `bypassed/muted/solo`. `StudioController` integra plan/runner y `UiCore`/`UiEvent` exponen `ToggleNodeBypass/Mute/Solo`. |
| Hot-swap del grafo | **Funcional:** `GraphRunner::new_carrying` conserva contadores por `node_id` y `seq`; `StudioController::hot_swap_graph`/`apply_graph_edit` compilan el candidato antes de publicar (rollback atómico si es inválido) sin detener `active`, el encoder ni la grabación; `toggle_node_{bypass,mute,solo}`/`set_graph`/`recompile_graph` usan el camino atómico. Tests de caos: swap válido, swap inválido, ciclo rechazado, cambio de resolución y caída del sink 9:16 con la grabación 16:9 intacta. |
| `.lcg` y presets | **Funcional:** `to_lcg`/`from_lcg` (`LIUCAST-GRAPH 2` + JSON canónico determinista), migración transparente de JSON v1 sin cabecera, `PRESETS` (`16:9-twitch`, `dual-16x9-9x16`, `local-mkv-1min`), `Graph::preset(name)` y CLI `liucast graph list-presets|preset|validate|migrate`; `record-live --graph PATH.lcg`; `UiCoreEvent::ApplyGraphPresetByName`. |
| `liucast record-live` | **Funcional Linux:** grabación local real a MKV con portal/PipeWire + ALSA + VA-API H.264 CBR y **AAC-LC por defecto** (`--audio-codec aac|pcm`, `--audio-bitrate` 16–320 kbps); enrutada por `liucast-stream` (`MultiStream` + sink de archivo) y validada con `parse_mkv` y `ffprobe`. **Dual 16:9 + 9:16** (`--dual-output/--dual-width/--dual-height/--dual-bitrate`): segunda sesión VA-API, `Compositor` vertical, `MultiStream` + `PacketRecorder` MKV independientes. Fuentes seleccionables para pruebas (`--video-source synthetic`, `--audio-capture alsa|synthetic`). `validate_recorded_mkv` valida pistas, `CodecPrivate`, timestamps monótonos, contabilidad, `av_first_offset_ms`/`av_last_offset_ms`/`av_drift_ms` (límite 100 ms); reporta latencia, CPU/GPU, `drop_reasons`, RSS (`/proc/self/status`) y VRAM (`/sys/class/drm/.../mem_info_vram_used`) a 1 Hz. |
| `liucast preflight` | **Funcional fail-closed:** valida parámetros de salida (resolución par, bitrate, IDR ≤ 10 s), GPU/encoder `Verified` por smoke real VA-API de 3 frames con los parámetros pedidos, captura PipeWire/Wayland portal + ALSA `Live`, handshake TLS 1.3 fail-closed real contra `rtmps://host:port` con verificación de cadena, y credencial de plataforma en llavero (`org.liucast.LiuCast`). Cualquier check `error` hace fallar el comando. Probado en host con VA-API + portal/PipeWire + ALSA + TLS `id.twitch.tv:443` (credencial en `MemorySecretStore` para el test). |
| Política RAW/sintético | **Bloqueada por defecto:** `OutputConfig.allow_synthetic=false`; `liucast-stream` rechaza al arrancar salidas externas con códec `RawRgba` y bloquea en runtime paquetes RAW hacia salidas externas (`DropReason::SyntheticBlocked`); `StudioController` bloquea fuentes RAW/sintéticas a destinos externos; `platform` lo valida sin relajar H.264 en RTMP; `RtmpSink`/`RtmpsSink` rechazan RAW antes de abrir red. `--allow-synthetic`/`set_allow_synthetic(true)` es solo una excepción de test. Salidas locales `File`/MKV no se bloquean. |
| VA-API H.264 Linux | **Live real:** carga dinámica `libva.so.2`/`libva-drm.so.2`, DRM `renderD*`, NV12, CBR, 30/60 FPS, keyframe interval, SPS/PPS/slice reales y muxado MKV. Probado en `1002:73ff` y `1002:1681`. |
| `liucast vaapi-smoke` | **Funcional:** codifica 60–120 frames de patrón real a MKV, valida avcC, NAL SPS/PPS/IDR/P, timestamps y bloques con `parse_mkv`. |
| MKV / FLV / fMP4 | **Funcional:** pistas comprimidas soportadas por cada contenedor, `CodecPrivate`, paquetes. MKV en streaming sin seek (Segment de tamaño desconocido, un cluster inmediato por bloque, sin `Duration`) y `parse_mkv` tolerante a truncamiento. fMP4 **fragmentado alineado a keyframes**: `write_packet` agrupa muestras y `flush_fragment()` emite `moof`+`mdat` y hace `flush` (público); `parse_fmp4` devuelve fragmentos completos y marca `truncated`. Tests unitarios de alineación y de corte en cada 11 bytes; integración `ffprobe_tolerance.rs` valida MKV y fMP4 completos/truncados con `ffprobe` (H.264+AAC). |
| Multistreaming | **Funcional:** dos salidas con lienzos/bitrates/FPS independientes, colas acotadas, descarte, workers, reconexión/backoff y métricas. Test de integración con 16:9 + 9:16 caído + MKV local usando `DropOldest` + resync por keyframe: backoff creciente, 16:9 y MKV reciben los 14 paquetes sin drops, 9:16 reconecta y entrega solo keyframe/resync; MKV válido de 14 bloques. |
| Doble lienzo | **Funcional:** escalado/recorte/letterbox RGBA de 16:9 a 9:16 con preservación de PTS/DTS. |
| RTMP | **Contrato TCP loopback probado:** handshake simple v3 completo, connect/createStream/publish confirmados, ID asignado, chunks/AMF0 y cabeceras/paquetes de fixture H.264/AAC, con timestamp AVC DTS. No valida captura/encoder/decodificacion ni ingesta de proveedor. Ver PROGRESO, seccion 22. |
| RTMPS | **Live en Linux, contrato local probado:** `SystemTls` TLS 1.3 fail-closed en `RtmpClient::connect_tls` y `RtmpsSink`; handshake real sin credenciales contra `id.twitch.tv:443` y `oauth2.googleapis.com:443` PASS historico. `RtmpsSink` real ingiere cabeceras/paquetes H.264/AAC de fixture sobre TLS autenticado con CA aislada; rechazos de CA y publish probados. ACK/PING durante lecturas probados: el servidor espera ACK por cada 16 bytes de un mensaje incompleto antes de permitir publish. Helpers solo con cfg(test)/feature opt-in test-support, sin cambiar confianza productiva. EMITIR en Linux reenvía H.264/AAC del pipeline `record-live`; la prueba local autenticada recibió A/V sintético. Falta emisión a proveedores reales. |
| TLS mínimo | **Live en Linux y compilado en Windows x64/ARM64:** TLS 1.3, X25519, AES-128-GCM-SHA256, SHA-256/HMAC/HKDF, X.509 v3, raíces del sistema (`crypt32` `ROOT` en Windows; archivos Linux), SAN/hostname, fechas, BasicConstraints/pathlen, KeyUsage, EKU y firmas P-256/RSA-SHA256. Fallo cerrado sin texto plano. |
| OAuth | **Live en Linux:** PKCE/state/loopback, `SystemOAuthClient` exchange/refresh sobre HTTPS verificado, `auth-token` guarda en llavero. No se ejecutó con credenciales reales. HTTP local limitado a loopback. |
| `hw-probe` | **Funcional:** GPU por PCI, VRAM/PCIe, estados de backend, caché y recomendación. Un `OutputProfile` pasa a `Verified` solo tras un encode real de 3 frames con dimensiones/códec/bitrate/fps/keyframe del perfil y NAL SPS/PPS/IDR/P válidos; si falla queda `ProbeFailed`; si no hay backend live queda `Unverified`. En el host ambos perfiles quedaron `Verified`. |
| Perfiles recomendados | **Funcional:** 16:9 1080p60 y 9:16 1080x1920@30; la validación es un smoke real, no una garantía de rendimiento sostenido. |
| Plataformas | **Funcional:** descriptores Twitch/YouTube/TikTok/RTMP/RTMPS, validación, planes con `allow_synthetic` y credenciales en llavero. RTMPS en Linux remite a `liucast preflight` en vez de declarar TLS ausente. |
| Chat Twitch | **Funcional (servidor simulado):** `platform::twitch_chat` habla IRCv3 sobre WSS/TLS 1.3 (`wss://irc-ws.chat.twitch.tv:443`, `net::ws::WebSocketClient`) o IRC crudo TLS (`irc.chat.twitch.tv:6697`); handshake `CAP REQ`/`PASS`/`NICK`/`JOIN`, `PING`→`PONG`, `PRIVMSG`→`EventBus` chat, `USERNOTICE`→alerta, `RECONNECT` y `msg_channel_suspended`. `liucast chat --platform twitch` los imprime; la UI pinta los últimos eventos reales en `CHAT`/`ALERTA`. **No validado contra servidor real.** |
| Chat YouTube | **Funcional (transporte simulado):** `platform::youtube_chat` hace `GET liveChatMessages.list` con `Authorization: Bearer` sobre `auth::http::get_system` (TLS 1.3 fail-closed), traduce `textMessageEvent`→chat, `superChatEvent`/`superStickerEvent`→donación y `member*`/`newSponsor*`→alerta; respeta `pollingIntervalMillis`, `nextPageToken`, `offlineAt` y backoff exponencial 403/429/5xx (5 s→60 s). **No validado contra la API real** (requiere token OAuth + `liveChatId`). |
| Eventos TikTok | **Contrato honesto + puente local no oficial:** `PlatformKind::TikTok` sigue `RequiresApproval`/`Contract`; `platform::tiktok_bridge` expone `parse_bridge_payload` y un servidor loopback `TikTokBridgeServer` (POST JSON con secreto opcional `X-TikTok-Bridge-Secret`) que no simula API oficial. |
| Widgets | **Funcional headless:** layouts JSON, placements por lienzo, snap/drag/resize, bus con backpressure y mock offline. |
| Mezclador y telemetría UI | **Funcional (fase 44):** `AudioChannel::{Mic,System,Master}` con `[MUTE]`/`[SOLO]` y ganancia `-/+` (clamp), 8 segmentos de vúmetro con niveles reales de `PreviewSink` (~10 Hz) y `MASTER` derivado de los canales audibles (su mute silencia todos); barra inferior con `CPU`, `GPU` (`vendor:device`), `ENC`, `FPS`, `DROPS`, `BITRATE`, `SALIDAS n ACTIVAS` (conteo, no booleano) y `RSS xMB | VRAM u/tMB` desde `sys::rss_kb`/`sys::vram_used_total_bytes` (muestreo a 1 Hz). Métricas locales de grabación (`RecordingMetrics{fps,bytes_written,packets_dropped,bitrate_bps,encoder}`) publicadas a 1 Hz desde `record-live` y mostradas por `telemetry_line` mientras hay grabación activa. `SISTEMA` sigue en `0.0` honesto (sin captura del monitor sink). |
| UI | **Funcional interactiva (v0.2.0, modo Nodos pulido):** `liucast-ui-core` con estado del estudio, snap a zonas seguras 16:9/9:16, dithering/ruido conmutables, bus mock y módulos separados `twitch`/`youtube`/`tiktok`/`rtmp`/`srt` con estados `Live`/`Contract`/`Unavailable`. `liucast-ui` añade ventana nativa X11 (`dlopen libX11.so.6`) y Win32 (user32/gdi32) con render software retro 960x540 (biseles, dithering Bayer, ruido ON/OFF), pestañas `ESCENAS`/`CAPAS`/`AGREGAR`, drag/resize/snap de widgets, modal `CFG`, vista `RAPIDO`/`NODOS` (`Tab`/`F6`), mezclador de audio en bits, telemetría, `[GRABAR]`/`[EMITIR]` separados, guardado de layout (`F1`) y grabación real a MKV en hilo aparte (`F5`); sin Wayland nativo. **Vista Nodos:** selección múltiple (`Ctrl`/`Shift+clic`), marquee (caja de selección), desconexión rápida (`Alt+clic` nodo/puerto), snap 24px, paleta/búsqueda por categoría (`ENTRADA`/`FILTRO`/`WIDGET`/`SALIDA`), miniaturas bitmap por nodo, `Supr` borra seleccionados e **inspector contextual** (panel derecho) con solo los controles del nodo (`CROP`/`ESC`, `GAN`/`MUTE`, `MOCK`, `TEXTO:` o `DESTINO:` editables con foco y `Esc`, `ESTADO:` honesto). `liucast ui [--headless] [--mock] [--duration-ms N]` abre la ventana o cae a headless sin fallar; con `--duration-ms` ejecuta bucle de estabilidad que publica eventos mock y muestrea RSS. |
| Replay | **Funcional:** ring buffer por tiempo/bytes, alineación a keyframes y exportación MKV/FLV/fMP4. |
| Audio comprimido | **Funcional:** encoder **AAC-LC interno** `no_std` (`crates/codec/src/aac.rs`): 44.1/48 kHz, mono/estéreo, CBR 16–320 kbps, ADTS + AudioSpecificConfig, `flush()` parcial y fixtures bit-exactos; limitado a un `global_gain` por canal, sin modelo psicoacústico ni M/S y solo bloques largos. `SoftwareSession` lo integra y `record-live` lo usa por defecto. `crates/audio` añade resampler con compensación de deriva y DSP (ganancia, soft limiter, noise gate, sidechain ducking). Opus/FLAC siguen siendo contrato/headers (sin encoder CELT/SILK ni FLAC real). |
| Estabilidad prolongada | **Medido (v0.2.0, host Linux x64):** 5 min continuos `record-live` dual 1280x720@30 + 720x1280@30 (synthetic, AAC-LC) con 0 drops/resyncs/reconnects, deriva A/V -8 ms, RSS 65 960→67 416 kB (pico 76 632) y VRAM estable; `ui --headless --mock --duration-ms` 60 s y 300 s con RSS +64 kB y `recent_events=8`. Detalle en la sección 3. No se ejecutó 1 h ni 1080p60. |
| Fuzzing de parsers | **Funcional (básico, determinista):** corpus LCG propio sin `cargo-fuzz` en MKV, fMP4 (`trun` acotado con `checked_div`), RTMP AMF0 (`MAX_AMF_DEPTH=32`), chunk (`MAX_PEER_CHUNK_SIZE=16 MiB`), URL y TLS 1.3 (records, handshake, AES-GCM, DER, curvas, RSA, X.509). |
| Control | **Funcional:** perfiles, escenas, fuentes, salidas, encoder, telemetría y recomendaciones HW. |
| LUT 1D/3D `.cube` | **Live en `record-live` y UI:** `crates/video/src/lut.rs` (`parse_cube`, `Lut`, `LutSpace::{Log,Rec709}`, `apply_lut_frame`, `apply_lut_frame_with_effects`, `LutCache`) con interpolación tetraédrica/trilinear, intensidad 0–100 %, bypass, orden antes/después de TRAMA/RUIDO, caché en memoria y `// TODO(opt-hw)` para AVX2/NEON; flags `--lut*` y parámetros de nodo `LUT`. Probado con `.cube` identidad y swap en `record-live` release (H.264+AAC, `ffprobe` OK). |
| Chroma key / luma key | **Live en `record-live` y UI:** `crates/video/src/key.rs` (`ChromaKeyConfig`, `LumaKeyConfig`, `apply_chroma_key`, `premultiply_keyed_frame`, `solid_frame`), el alpha keyed se aplana a negro opaco (`FilterChain::flatten_keyed`) antes de NV12 para evitar halos en 16:9/9:16; `--chroma-key`, `--key-*`, `--luma-key` y nodo `CHROMA KEY`. Garbage matte y `luma_key.invert` existen en el contrato pero no se exponen en parser/UI. |
| Color/formatos | **Live (etiquetado):** `crates/video/src/color.rs` (`BT709_LIMITED/FULL`, `BT2020_LIMITED/FULL`, `TransferFunction::{Sdr,Pq,Hlg}`) y `crates/codec` (`VideoColorInfo`, `*_config_with_color`) escriben metadatos en SPS H.264/H.265/AV1; `--transfer pq|hlg` verificado con `ffprobe` (`color_transfer=smpte2084`, `color_space=bt2020nc`, `color_range=pc`). `BGRA8`/`RGBA8`/`BGRX8`/`RGBX8` con `expand_padding_byte`; `P010` declarado y convertido (`rgba_to_p010`/`p010_to_nv12`) pero **el 10-bit real en VA-API no se implementa** (rechazo honesto). HDR real/tone mapping no; solo etiquetado. |
| `record-live` filtros | **Funcional (Linux):** `FilterChain`/`LutStage` en `crates/app/src/record_live.rs` combinan CLI > parámetros de nodos `LUT`/`CHROMA KEY`/`COLOR/TRAMA` > defaults, aplican LUT/key/color/dither/ruido antes o después de la conversión NV12 (`apply`, `flatten_keyed`, `encoder_effects()`), degradan honesto en frames no 4-byte (warn único) y pasan los toggles `dither`/`noise`/`bayer` desde `ChromeState` de la UI (`recording_filter_arguments`). |
| Empaquetado | **Funcional:** `cargo run -p xtask -- package` genera `.deb` amd64/arm64, `.exe` Windows x64/arm64 y `SHA256SUMS.txt` deterministas en `dist/` (ignorado por Git). |

### Detectado, contrato o no disponible

| Área | Estado real |
|---|---|
| Vulkan Video / V4L2 M2M / NVENC / AMF / QSV | **Detected** si el runtime está presente; sesiones no implementadas. |
| H.265/AV1/VP9 en VA-API | **H.265/HEVC Live en Linux:** detección real de entrypoint/profile por render node, VPS/SPS/PPS + IDR + TRAIL_R con RPS, `vaapi-smoke --codec h264|hevc|av1` (probado en `1002:73ff`/`1002:1681`); tras smoke, `hw-probe` marca `Verified` solo ese códec+perfil. **AV1:** se detecta en el render node pero la AMD RX 6600M no expone entrypoint de encode (`Unsupported` honesto, sin fallback a H.264). **VP9:** contrato. |
| Media Foundation / NVENC / AMF / QSV Windows | **Detectados por carga de DLL** y compilados en la matriz; sin ejecución nativa Windows. |
| V4L2 / WGC | **Contrato compilado y detección**; sin sesión (WGC item/frame pool sin implementar). |
| DXGI Desktop Duplication / WASAPI | **Live compilado en Windows x64/ARM64** (`capture::windows::dxgi`/`wasapi`, thread dedicado + cola acotada, staging BGRA/RGBA, PCM S16_LE con `AUTOCONVERTPCM` y respaldo F32→S16, loopback por `device` con "loopback"); sin ejecución nativa Windows. |
| Captura Linux sin master DRM / formatos KMS no lineales | **Fallo explícito:** bajo KWin Wayland `GETFB2` no entrega handles sin DRM master; el fallback KMS solo soporta framebuffer primario lineal 8-bit (XRGB/ARGB/XBGR/ABGR). |
| 10-bit `P010` real y HDR | **Solo contrato/etiquetado:** `rgba_to_p010`/`p010_to_nv12` existen en `crates/video/src/pixel.rs` y `PixelFormat::P010` en `crates/codec`, pero VA-API rechaza 10-bit (`Unsupported` honesto) y no hay tone mapping PQ/HLG; `--transfer pq|hlg` solo escribe metadatos. |
| Filtros de vídeo fuera de `record-live` | **Parcial:** LUT/chroma/luma/color/dither/ruido se aplican en `record-live` (Linux) y se editan en la UI; la vista Nodos no ejecuta aún conversiones en el motor (`liucast-graph` modela nodos y parámetros; los kernels viven en `liucast-video`). `lut_compare` (A/B) es solo UI, garbage matte y `luma_key.invert` no se exponen en parser/UI, y `NoiseConfig` solo tiene ON/OFF (sin intensidad en `record-live`; `noise_intensity` de UI no se usa). `--lut-space log` aplica una curva Log→Rec709 aproximada (`powf(2.2)*1.2`). |
| `record` comprimido con audio | **Limitado:** `record` clásico sigue siendo sintético (RAW/PCM/AAC vía `SoftwareSession`); `record-live` cubre Linux con VA-API H.264 (+ H.265 en `vaapi-smoke`) y audio AAC-LC o PCM. Opus/FLAC como encoder de grabación siguen en contrato (solo headers/`CodecPrivate`), y `record --video-codec h264 --audio-codec aac` sin backend combinado falla explícita. |
| SRT | **Contract:** codecs de paquetes y handshake; sin caller/listener, ACK, pérdida ni cifrado extremo a extremo. |
| WHIP/WebRTC | **Contract:** señalización HTTP/SDP; sin ICE, DTLS, SRTP ni medios. |
| TLS fuera de Linux | **Live compilado en Windows x64/ARM64:** `tls::trust` carga el almacén `ROOT` vía `crypt32` (`CertOpenStore`/`CertEnumCertificatesInStore`) para LOCAL_MACHINE y CURRENT_USER; fuera de Linux/Windows sigue `Unsupported` fail-closed. Sin ejecución nativa Windows. |
| TLS avanzado | **No soportado explícitamente:** TLS 1.2, HelloRetryRequest, PSK/resumption, 0-RTT, grupos no X25519, OCSP/CRL online e IDNA. |
| UI nativa de widgets | **Interactiva en el host Linux X11 (XWayland):** render software retro con interacción de puntero (drag/resize/snap/click), pestañas, modal `CFG`, vista de nodos con selección múltiple/marquee/desconexión rápida/snap/paleta e inspector contextual, mezclador y grabación real; Win32 compilada en la matriz pero sin ejecución nativa; sin Wayland nativo ni renderer GPU. `liucast-ui-core` separa los módulos de plataforma y protocolo con estados explícitos. |

### Empaquetado determinista y omisión de Blood

`crates/xtask/src/package.rs` implementa en Rust puro `ar`, ustar, gzip con
bloques stored, CRC32, MD5, SHA-256 y los `.deb`. No invoca `dpkg-deb`, `ar`,
`tar`, `gzip` ni scripts. Fija mtime `1704067200`, uid/gid 0, orden de entradas,
modos y `Installed-Size` calculado por longitudes; los `.deb` incluyen
`debian-binary`, `control.tar.gz`, `data.tar.gz`, `control`, `md5sums`,
`/usr/bin/liucast` y copyright. `SHA256SUMS.txt` se ordena por nombre y cubre
los cuatro artefactos (nunca a sí mismo). Los builds usan
`SOURCE_DATE_EPOCH=0`, `TZ=UTC`, `LC_ALL=C`, `CARGO_INCREMENTAL=0`, remap de
rutas, strip, `codegen-units=1` y `/Brepro` en PE. La salida por defecto es
`dist/`, ignorada por `.gitignore`; el workflow verifica que el checkout quede
limpio y que `sha256sum -c SHA256SUMS.txt` pase.

`LIOCAST_BLOOD_SKIP_BUILD` es el único flag de omisión del build de Blood.
Acepta `1`/`true`/`yes`/`on` para omitir y `0`/`false`/`no`/`off`/ausencia para
compilar; otro valor falla el build script. `xtask matrix` y `xtask package`
compilan el runtime Blood real en los cuatro targets soportados. Linux usa
stub Rust explícito solo cuando se omite; el paquete ARM64 se compila con
`aarch64-unknown-linux-musl` y enlaza la staticlib real de Blood.
`cargo run -p xtask -- windows-dll [--target <triple>] [--release] [--no-build]`
fuerza `LIOCAST_BLOOD_SKIP_BUILD=0`, construye la DLL y valida su cabecera PE
(machine y las 6 exportaciones requeridas) con un parser Rust interno; desde
Linux usa `cargo-xwin` automáticamente y en un host Windows requiere `LIB`
(Developer Command Prompt). `--no-build` valida una DLL ya generada.

**Limitación Windows:** el callback `liucast_host_emit` impide enlazar la DLL
con el paquete `blood/probe`; para Windows existe `blood/probe-win` (solo
`liucast_blood_probe_pure`, sin importaciones de host). `crates/blood/build.rs`
resuelve las librerías MSVC desde `LIB` o el caché de cargo-xwin y compila
`liucast_blood_probe.dll` tanto para `x86_64-pc-windows-msvc` como para
`aarch64-pc-windows-msvc`, copiándola a `target/<triple>/<profile>/` (verificado
con `LIOCAST_BLOOD_SKIP_BUILD=0 cargo check -p liucast-blood --target *-windows-msvc`
y `cargo xwin build -p liucast-app`: la DLL exporta `liucast_blood_probe_pure`,
`blood_thread_enter/leave`, `blood_last_trap_code/msg`, `blood_cdylib_last_trap`
y el `.exe` importa `dxgi.dll`/`d3d11.dll`). La carga en runtime busca
`LIOCAST_BLOOD_LIBRARY` (variable), la DLL hermana del `.exe` y la ruta de
build. Si `LIB` y el caché de cargo-xwin faltan, el build script avisa y activa
`blood_skip_build`. **Sin ejecución nativa Windows** (solo compilación/enlace).

## 2. Matriz de compilación y tests

Comandos ejecutados el 2026-12-28 desde `liucast/` (versión `0.2.0`); **re-verificados el 2026-12-29 en la fase 45** (LUT/chroma key/color/`FilterChain`, sin cambios en la matriz):

- `cargo run -q -p xtask -- verify`: **PASS** (log en `target/verify-0.2.0.log`).
- `cargo run -q -p xtask -- matrix`: **4/4 PASS** (log en `target/matrix-0.2.0.log`, `exit 0`), ejecutando por objetivo
  `cargo check --workspace --all-targets` y `cargo clippy --workspace
  --all-targets --target <triple> -- -D warnings`.
- `cargo test --workspace -- --test-threads=1`: **PASS**, 464 passed, 0 failed,
  11 ignored (incluye los tests nuevos de `capture` Windows/WASAPI que corren en
  Linux host, los de `record-live` dual/AAC, `ui-core` y `ui`). **Fase 45
  (2026-12-29, CI simulada sin Wayland/portal/ALSA/DRM):** 603 passed, 0
  failed, 12 ignored.
- `cargo run -q -p xtask -- windows-dll --target x86_64-pc-windows-msvc` y
  `--target aarch64-pc-windows-msvc`: **PASS**; compila/enlaza la DLL con
  `cargo-xwin`, valida machine `0x8664`/`0xAA64` y las 6 exportaciones
  requeridas con el parser PE interno (`6 exported names`).
- `cargo run -p xtask -- package`: **PASS**; artefactos repetidos byte a byte
  idénticos en dos ejecuciones y `sha256sum -c SHA256SUMS.txt` PASS.
- `cargo run -p liucast-app -- vaapi-smoke --frames 60 --fps 30 --output ...`:
  **PASS** en AMD `1002:73ff`; 60 frames, 2 keyframes, 60 packets, MKV válido.
- `cargo test -p liucast-capture -- --ignored --nocapture`: **PASS**;
  `real_portal_video_and_alsa_audio_capture` capturó 3 frames reales por
  `xdg-desktop-portal` ScreenCast + PipeWire (2560x1440 Bgra8) y 0.1 s de PCM
  ALSA 48 kHz estéreo.
- `target/release/liucast record-live --output target/live-10s-final.mkv --duration-ms 10000`:
  **PASS**; 10 s reales con portal/PipeWire + ALSA + VA-API H.264 + PCM a MKV
  (9 604 410 bytes), validado con `parse_mkv` y `ffprobe` (H.264 2560x1440
  `30/1` + PCM S16LE 48000 Hz estéreo). Métricas en la sección 3.
- `cargo test -p liucast-app --test reconnect_mkv -- --nocapture`: **PASS**;
  integración de 16:9 + 9:16 con caída simulada + MKV local, `DropOldest`,
  backoff creciente (20/40/80 ms) y resync por keyframe; 16:9 y MKV reciben
  todos los paquetes y el MKV parsea 14 bloques.
- `cargo test -p liucast-app preflight::tests::real_preflight_host_checks -- --ignored --nocapture`:
  **PASS**; GPU AMD `1002:73ff`/`1002:1681`, encoder VA-API `Verified` con smoke
  real 1280x720@30 CBR 2500 kbps IDR 30 (3 frames, 31303 bytes, driver Mesa
  radeonsi), captura `wayland-portal`+`alsa` live, TLS 1.3 fail-closed contra
  `id.twitch.tv:443`; credencial inyectada con `MemorySecretStore`.
- Tests de política RAW/sintético (`stream`, `control`, `platform`, `transport`):
  **PASS** dentro de `xtask verify`; bloqueo por defecto, override explícito de
  test y salidas `File`/MKV locales permitidas.
- Tests ignorados de hardware `real_amd_h264_smoke`: **PASS** en
  `/dev/dri/renderD128` (`1002:73ff`) y `/dev/dri/renderD129` (`1002:1681`),
  perfiles High/Main/Baseline, 30/60/29.97 FPS.
- `cargo test -p liucast-net real_twitch_handshake_without_credentials -- --ignored`:
  **PASS** contra `id.twitch.tv:443`.
- `cargo test -p liucast-net real_google_handshake_without_credentials -- --ignored`:
  **PASS** contra `oauth2.googleapis.com:443`.
- `cargo test -p liucast-secrets -- --ignored --test-threads=1`: **PASS**.
- `target/release/liucast record-live --video-source synthetic --audio-capture synthetic --output target/stability-5min-16x9.mkv --dual-output target/stability-5min-9x16.mkv --width 1280 --height 720 --fps 30 --bitrate 4000 --dual-width 720 --dual-height 1280 --dual-bitrate 4000 --audio-codec aac --duration-ms 300000`:
  **PASS**; 5 min continuos dual 16:9+9:16, 9 002 paquetes vídeo / 14 067 audio, 301 keyframes, 0 drops, deriva A/V -8 ms, `ffprobe` OK en ambos MKV. Cifras en la sección 3.
- `target/release/liucast ui --headless --mock --duration-ms 60000` y `--duration-ms 300000` (en paralelo con la grabación): **PASS**; bucle de 50 ms, 1 196/5 976 eventos y snapshots, RSS estable (+64 kB), `recent_events=8`.
- `cargo build --release -p liucast-app`: **PASS** (aviso no fatal de DLL de Blood omitida solo en el `.exe` Windows cruzado).

| Verificación | Linux x64 | Linux ARM64 | Windows x64 | Windows ARM64 |
|---|---|---|---|---|
| `cargo check --all-targets` | PASS | PASS | PASS | PASS |
| `clippy -D warnings` | PASS | PASS | PASS | PASS |
| Tests Rust ejecutados | **464 passed, 0 failed, 11 ignored** | No ejecutados | No ejecutados | No ejecutados |
| Módulos nuevos/ampliados | `record-live` dual 16:9/9:16 + AAC-LC + synthetic, `ui` interactiva y estabilidad headless, `ui-core` `publish_next_mock_event`, `container`/`rtmp`/`mkv`/`net` fuzzing, `vaapi` H.265, `hw-probe` smoke por códec, `xtask` package 0.2.0 | Solo compilación | Solo compilación | Solo compilación |
| Self-test MKV | PASS: 2 pistas, 8 bloques | No ejecutado | No ejecutado | No ejecutado |
| Blood `check`/`test`/`lint` | PASS: 1 sonda + 1 probe-win + 3 core | No ejecutado; stub Rust | Loader + DLL `liucast_blood_probe.dll` compilada/enlazada (`cargo xwin build`) | Loader + DLL compilada (`cargo check`) |
| Runtime de aplicación | Host Linux x64 (X11/XWayland): UI interactiva, `record-live` dual 5 min, UI headless 60/300 s, VA-API H.264+H.265, preflight host | Solo check/clippy/package musl | Solo check/clippy/package | Solo check/clippy/package |

`xtask package`: **PASS**; `dist/liucast_0.2.0_{amd64.deb,arm64.deb,windows_x64.exe,windows_arm64.exe}` y `SHA256SUMS.txt` (4 líneas) generados; `sha256sum -c SHA256SUMS.txt` OK (4/4).

**Nota de verificación 2026-12-29 (fase panel izquierdo + inspector contextual):**
sobre el mismo HEAD (`76f48bb`) más la fase de `ui-core`/`ui`/`app` descrita en
la sección 4 (punto 28):

- `cargo run -q -p xtask -- verify`: **PASS** (all checks passed).
- `cargo run -q -p xtask -- matrix`: **4/4 PASS** (Linux x64, Linux ARM64,
  Windows x64, Windows ARM64; aviso esperado «Blood DLL build skipped for
  Windows»).
- CI simulada (`env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS -u
  XDG_RUNTIME_DIR -u DISPLAY`) con `cargo test --workspace --
  --test-threads=1`: **546 passed, 0 failed, 12 ignored** (`liucast-ui` 51 + 1
  ignored, `liucast-ui-core` 42, `liucast-app` 35 + 1 ignored).
- `cargo fmt --all -- --check`: clean. Inventario: 562 `#[test]` en `crates/`,
  77 `TODO(opt-hw)` en `crates/` (sin incremento en esta fase).
- Límites: `dump_ui_bmps_for_visual_review` es `#[ignore]` (BMPs se revisan a
  mano; no hay prueba visual automatizada); la edición de parámetros usa el
  camino atómico `StudioController::set_node_param` ya verificado en la fase
  de hot-swap.

**Nota de verificación 2026-12-29 (fase 44: mezclador MASTER/SOLO/ganancia, telemetría de memoria y métricas de grabación en vivo):**
sobre `HEAD` `325792f` más los cambios descritos en la sección 4 (punto 31):

- `cargo run -q -p xtask -- verify`: **PASS** (all checks passed).
- `cargo run -q -p xtask -- matrix`: **4/4 PASS** (Linux x64, Linux ARM64,
  Windows x64, Windows ARM64; aviso esperado «Blood DLL build skipped for
  Windows»).
- CI simulada (`env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS -u
  XDG_RUNTIME_DIR -u DISPLAY`) con `cargo test --workspace --
  --test-threads=1`: **555 passed, 0 failed, 12 ignored**.
- `cargo fmt --all -- --check`: clean. Inventario: 571 `#[test]` en `crates/`,
  80 `TODO(opt-hw)` en `crates/` (+9 tests y +3 `TODO` respecto a la fase 43).
- QA real en host Linux (X11, 2560x1440, `./target/debug/liucast ui` con
  `LIOCAST_LOG=trace LIOCAST_LOG_FILE=target/ui-qa.log`): arrancó
  `modules=[("twitch", Live), ("youtube", Live), ("tiktok", Contract),
  ("rtmp", Live), ("srt", Contract)]`; `F5` inició grabación real VA-API
  2560x1440 H.264+AAC a MKV; la barra inferior se leyó por OCR con
  `FPS 2 | DROPS 0 | BITRATE 1639 KBPS | SALIDAS ... ACTIVAS`; al cancelar
  (`F5`) la UI conservó el MKV usable
  (`grabacion guardada: /home/marcy/Videos/liucast-1798535894.mkv (3.9 MB) |
  aviso: ...`, `ffprobe`: `h264,2560,1440` + `aac`) y el throttle de avisos
  de cola llena registró 4 avisos en ~12 s (antes ~411). En build debug a
  2560x1440 la grabación rinde ~2–25 fps y falla el límite de deriva 100 ms
  por coste CPU, no por lógica; `record-live` en release a 2560x1440 mide
  30.02 fps con 61 ms de deriva.

La matriz no ejecuta binarios cruzados ni valida drivers. Los `.exe` de
`xtask package` se generan con `cargo-xwin` y `LIOCAST_BLOOD_SKIP_BUILD=1`
(empaquetado determinista sin DLL); en cambio `cargo xwin build -p liucast-app`
con `LIOCAST_BLOOD_SKIP_BUILD=0` sí compila `liucast_blood_probe.dll` junto al
`.exe` en `target/<triple>/debug/` (verificado x64 y ARM64; enlaza con `LIB` o
el caché de cargo-xwin). Los `.deb` Linux enlazan la staticlib real de Blood
(amd64 glibc y arm64 musl estático). `liucast vaapi-smoke` y `hw-probe
--refresh` sí se ejecutaron en el host con dos GPUs AMD.

## 3. Hot paths y `TODO(opt-hw)` priorizados

Tres hot paths se midieron antes de optimizar y ahora tienen kernels SIMD con
fallback escalar portable y detección runtime. Las cifras son microbenchmarks
`--release` del host x86_64; no se extrapolan a ARM64 ni a throughput de red.

| Hot path / carga | Antes | Después | Mejora |
|---|---:|---:|---:|
| `rgba_to_nv12`, 30 frames BGRA 2560x1440 | 259.917 ms; 425.49 Mpixel/s | 146.781 ms; 753.45 Mpixel/s | **1.77×**; −43.5 % tiempo |
| TLS AES-128-GCM, 128 registros de 16 KiB | 263.497 ms; 7.59 MiB/s | 8.312 ms; 240.61 MiB/s | **31.70×**; −96.8 % tiempo |
| TLS SHA-256, 256 entradas de 16 KiB | 19.064 ms; 209.83 MiB/s | 3.323 ms; 1203.69 MiB/s | **5.74×**; −82.6 % tiempo |

Comandos reproducibles (tests ignorados de perfilado, `--nocapture`):
`cargo test --release -p liucast-encoder profile_nv12_conversion -- --ignored --nocapture`,
`cargo test --release -p liucast-net profile_tls_record_crypto -- --ignored --nocapture` y
`cargo test --release -p liucast-net profile_tls_sha256 -- --ignored --nocapture`.
Las pruebas normales comparan SIMD contra escalar bit a bit para NV12 (RGBA/BGRA,
stride y colas), AES-GCM (longitudes parciales/múltiples y GHASH) y SHA-256
(128 bloques con estado/chunk variables), además de FIPS/GCM/HMAC/HKDF.

### Primitivas TLS candidatas a SIMD/Assembly

| Archivo / función | x86_64 | aarch64 | Prioridad / condición |
|---|---|---|---|
| `crates/net/src/tls/aes_gcm.rs` — `Aes128Gcm::seal/open` (AES-CTR + GHASH) | **Implementado:** AES-NI + PCLMULQDQ, selección por CPUID y fallback escalar; GHASH bit-reverse + reducción GF(2^128) equivalente | **Implementado:** ARMv8 AES + PMULL con detección runtime y fallback | **Medido:** 7.59→240.61 MiB/s en registros de 16 KiB; FIPS/GCM y equivalencia escalar PASS. Sigue siendo control RTMPS/OAuth, no transporte de medios. |
| `crates/net/src/tls/crypto.rs` — `sha256`, `hmac`, `hkdf_*` | **Implementado:** SHA-NI (`sha256rnds2/msg1/msg2`) + SSSE3/SSE4.1 con fallback escalar | **Implementado:** ARMv8 SHA2 + NEON con fallback escalar | **Medido:** 209.83→1203.69 MiB/s en 16 KiB; vectores SHA/HMAC/HKDF y equivalencia por bloque PASS. |
| `crates/net/src/tls/x25519.rs` — `x25519` (campo GF(2^255-19), Montgomery) | ADX/BMI2/MULX para multiplicación 64x64 con carry; posible vectorización limitada | NEON 64-bit limbs y swap condicional vectorizado; no hay extensión cripto estándar para X25519 | **P1**; solo si el handshake se vuelve cuello de botella o se multiplexan muchas conexiones. |
| `crates/net/src/tls/p256.rs` — campo, escalar y `verify_p256_sha256` | ADX/BMI2/MULX y reducción Montgomery especializada; AVX2 solo si se procesan lotes | NEON `umulh`/64x64 y reducción; evitar rutas no constant-time | **P2**; verificación de certificado es fría por conexión. Comparar contra implementación escalar con vectores RFC 6979. |
| `crates/net/src/tls/rsa.rs` — `RsaPublicKey::verify_pss_sha256/pkcs1_sha256`, modexp Montgomery | ADX/MULX/AVX2 multi-limb; ventana fija y cmp constante | NEON/`umulh` multi-limb; sin asm específico salvo perfilado | **P2**; RSA solo en cadenas/certificados que lo elijan; P-256 suele ser más frecuente. |
| `crates/net/src/tls/record.rs` — `TrafficState::seal/open`, framing y copias | AVX2/SSE2 para XOR/copias y ensamblado de registro; AEAD es el coste dominante | NEON load/store y XOR | **P2**; primero eliminar `Vec` intermedios por registro en Rust. |
| `crates/net/src/ws.rs` — `sha1`, `send_frame` (máscara inline), `poll_message` | SHA-1 escalar por handshake; XOR de máscara byte a byte; `TODO(opt-hw)` ya marcados en `sha1` (SHA-NI/ARMv8) y en `send_frame` (AVX2/NEON) | NEON XOR y SHA-1 ARMv8 | **P2**; solo importa con muchas conexiones WebSocket (chat Twitch) o mensajes grandes. |
| `crates/platform/src/youtube_chat.rs` — `poll_once`/`event_from_item` | JSON parseado completo por poll; evaluar parser incremental y reutilización de buffers si el polling crece | Igual | **P3**; el coste dominante es la latencia de red y el intervalo de polling (≥1 s). |
| `crates/net/src/tls/x509.rs`, `der.rs`, `trust.rs` — parseo DER/PEM/hostname | Escáner SIMD de tags/longitudes solo si hay perfilado de handshakes masivos | NEON equivalente | **P3 código frío**; no justifica asm hoy. |

Algoritmos descartados por seguridad/alcance hasta nueva decisión: SHA-1/MD5
para firmas TLS (MD5 solo se usa en `md5sums` del paquete, no como seguridad),
TLS 1.2, curvas no NIST/X25519 sin auditoría, RSA PKCS#1 en CertificateVerify
TLS 1.3 y cualquier atajo que degrade a texto plano.

### P0 — captura, conversión y zero-copy

| Archivo / función | Trabajo recomendado |
|---|---|
| `crates/app/src/record_live.rs` — `PortraitVideoLane::encode` (`TODO(opt-hw)`) | **Actualizado:** carril vertical en worker propio, cola acotada de un frame y transferencia por ownership, sin copia profunda. Cierre drena/flush/join; fallo vertical no interrumpe horizontal. Dual sintético 1080p, release 60 s: 29.97 fps ambos y cero skips/drops. Composición/conversión siguen en CPU; GPU/DMA-BUF y captura física prolongada pendientes. Véase PROGRESO sección 9. |
| `crates/control/src/lib.rs` — `hot_swap_graph`/`recompile_graph`/`toggle_node_*` (`TODO(opt-hw)`) | Cada edición o toggle clona el `Graph`, recompila el `BranchPlan` (Vec/BTreeMap nuevos) y reconstruye el `GraphRunner` copiando slots atómicos; además `sync_graph_controller` replica el grafo UI→control. Publicar el plan con RCU/ArcSwap, reutilizar slots en sitio y precompilar el plan sin lock de escritor para que los toggles no asignen en vivo. |
| `crates/graph/src/lib.rs` — `GraphRunner::new_carrying` (`TODO(opt-hw)`) | El swap copia cada `AtomicU64` del slot anterior a un `NodeSlot` nuevo en un `Vec` nuevo; reutilizar el almacenamiento de slots en sitio o con `ArcSwap` y publicar solo el delta de flags para que el hot-swap sea O(1) sin allocs. |
| `crates/graph/src/lib.rs` — `compile_with_availability` (`TODO(opt-hw)`) | El plan por rama se recompila en cada cambio de flags y construye `Vec`/`BTreeMap` nuevos; el motor de ejecución debería reutilizar planes/índices precalculados y contadores atómicos por nodo sin locks. |
| `crates/graph/src/lib.rs` — `node_availability` (`TODO(opt-hw)`) | Cada consulta puede tocar filesystem/sysfs para detectar disponibilidad; cachear por sesión y refrescar en `probe`/`preflight` en lugar de por frame. |
| `crates/graph/src/lib.rs` — `GraphRunner::cache` (`TODO(opt-hw)`) | La caché de último frame/segmento por nodo está modelada como contadores `cache_hits/cache_misses`; el almacenamiento real de frames en `Arc`/pool sin copia queda para la fase de ejecución de medios. |
| `crates/ui/src/native/mod.rs` — `draw_node_thumbnail`, `draw_graph_panel` (`TODO(opt-hw)`) | **Parcial (fase 42):** `draw_node_thumbnail` dibuja la miniatura cacheada del último frame real por nodo (`GraphRunner::record_thumbnail`/`thumbnail`, 12x10 máx., `UiCore::set_node_thumbnail`) y cae al mapa de bits estático si no hay caché. Sigue pendiente el repintado completo del inspector/grafo en CPU cada frame software y el `seqlock`/doble buffer de thumbnails (hoy `BTreeMap` bajo mutex con clones). |
| `crates/app/src/record_live.rs` — `PreviewSink::publish_frame`, `downscale_frame_to_rgb` (`TODO(opt-hw)`) | **Nuevo (fase 42):** puente preview→UI con downscale nearest escalar (RGBA8/BGRA8/NV12/YUV420p, 160x90 / 90x160, throttle 500 ms) y swap de buffers. Optimizar en fase Sol con kernel SIMD downscale/color o importación DMA-BUF/VA-API para que el hilo de captura no toque píxeles de preview. |
| `crates/ui/src/native/mod.rs` — `paint_monitor`, `draw_preview_monitor` (`TODO(opt-hw)`) | **Nuevo (fase 42):** monitor dual `PREVIA/PROGRAMA 16:9` + visor `9:16` con blit nearest escalar del último frame real (o patrón dither etiquetado en MOCK / `SIN SENAL`). Siguiente: import DMA-BUF/VA-API zero-copy y dirty-rect upload en lugar de repintar todos los píxeles. |
| `crates/ui/src/native/mod.rs` — `render_ui_sized`, `layout_for` (`TODO(opt-hw)`) | **Nuevo (fase 42):** viewport adaptable con base 1280x720 (MIN 960x540, MAX 3840x2160) manteniendo el modo compacto 960x540 con coordenadas históricas. El renderer wide sigue siendo software escalar; evaluar dirty-rect y SIMD fill/dither cuando el resize esté en uso continuo. |
| `crates/control/src/lib.rs` — mapeo `OutputConfig`→nodo (`TODO(opt-hw)`) | `StudioController` no guarda aún el id del nodo del grafo en `OutputConfig`; añadirlo para refrescar `drop_reasons`/`resyncs` reales en `GraphRunner::note_drop` en cuanto el motor ejecute el grafo. |
| `crates/app/src/record_live.rs` — `open_portrait_setup` (`TODO(opt-hw)`) | El carril 9:16 sigue siendo CPU-only (crop/scale/NV12 + encode); compartir la subida de textura/VA-API surface entre las dos salidas o usar DMA-BUF zero-copy. |
| `crates/sys/src/lib.rs` — `rss_kb`, `vram_used_total_bytes` (`TODO(opt-hw)`) | **Nuevo (fase 44):** `rss_kb()` parsea `/proc/self/status` con un `String` nuevo por muestra y `vram_used_total_bytes()` escanea `/sys/class/drm/card*/device` en cada llamada; cachear fd/archivo y la tarjeta del encoder elegido (host con dos GPUs) y mantener el muestreo a 1 Hz. |
| `crates/app/src/record_live.rs` — `PreviewSink::system_peak_bits` (`TODO(opt-hw)`) | **Nuevo (fase 44):** el nivel `SISTEMA` del mezclador permanece en `0.0` honesto hasta que una fuente capture el monitor sink (PipeWire/ALSA) o el loopback de WASAPI y publique su pico; hoy solo `MIC` tiene pico real. |
| `crates/app/src/record_live.rs` — `video_worker` | **Implementado:** aislamiento del encoder vertical en `PortraitVideoWorker`; prueba determinista de saturación y drenaje, con skips raw separados de drops de paquetes. Sigue pendiente compartir superficies GPU sin readback. |
| `crates/codec/src/aac.rs` — `AacLcEncoder` (`TODO(opt-hw)`) | MDCT 2048 puntos escalar `f64` por canal y reconstrucción de frame ~20 veces en la búsqueda de ganancia; vectorizar mariposas AVX2/FMA/NEON y cachear el frame reconstruido. |
| `crates/codec/src/opus.rs` — `OpusEncoder` (`TODO(opt-hw)`) | Contrato sin CELT/SILK; implementar MDCT/bandas/energía con bloques cortos AVX2/NEON y FEC opcional. |
| `crates/video/src/lut.rs` — `apply_lut_frame`, `apply_lut_frame_with_effects`, `sample_*`, `parse_cube` (`TODO(opt-hw)`) | **Nuevo (fase 45):** muestreo f32 escalar por píxel de la tabla 3D (tetraédrico o trilinear) y segundo pase RGB escalar (`apply_effects_plane_frame`) cuando `lut_order=despues`; vectorizar con AVX2/FMA y NEON, fusionar con la conversión NV12 y eliminar el pase extra de efectos. |
| `crates/video/src/key.rs` — `apply_chroma_key`, `premultiply_keyed_frame` (`TODO(opt-hw)`) | **Nuevo (fase 45):** conversión Cb/Cr, comparación de color, suavizado y spill suppression escalares por píxel; SIMD AVX2/NEON con clamp/flags bit-exactos y procesar en bloques 2x2 alineados a la conversión NV12. |
| `crates/video/src/pixel.rs` — `rgba_to_p010`, `p010_to_nv12`, `expand_padding_byte` (`TODO(opt-hw)`) | **Nuevo (fase 45):** kernels escalares para 10-bit y padding BGRX/RGBX; AVX2/NEON cuando VA-API/salida 10-bit real exista, manteniendo oráculo escalar. |
| `crates/app/src/record_live.rs` — `FilterChain::apply`, `FilterChain::flatten_keyed` (`TODO(opt-hw)`) | **Nuevo (fase 45):** `apply` y `flatten_keyed` corren en el mismo hilo `video_worker` antes de cada encode (copia `solid_frame`+blend por frame keyed); usar pool de frames, `Arc` sin copia y un hilo por rama para que 9:16 no frene 16:9. Con `--lut-order despues` los efectos salen del encoder VA-API y se aplican por píxel en CPU (2.º pase), perdiendo el kernel fused NV12 SIMD. |
| `crates/video/src/nv12.rs` — `rgba_to_nv12` con `PixelEffects` (`TODO(opt-hw)`) | **Nuevo (fase 45):** efectos dither/ruido dentro de la conversión (dispatch `liucast_video` AVX2/NEON bit-exact); medir coste del ruido por muestra y considerar tabla precomputada por fila. |
| `crates/ui/src/native/mod.rs` — `render_ui` (`TODO(opt-hw)`) | Render software 960x540 en CPU (biseles, glifos, dither, ruido) por frame; evaluar dirty-rect / SIMD fill+dither y blit X11/Win32 sin copia. |
| `crates/capture/src/linux/pipewire.rs` — `process_callback`/`copy_pipewire_buffer` | Copia actual: un `memcpy` por frame desde el buffer BGRx/RGBx mapeado de PipeWire a `Vec<u8>` con `stride` (ver `TODO(opt-hw)`). Importar DMA-BUF directamente como superficie VA-API (`vaCreateSurfaces`/modifiers) y conversión BGRx→NV12 SIMD AVX2/NEON para eliminar copia y conversión CPU. |
| `crates/encoder/src/vaapi.rs` — `rgba_to_nv12` | **SIMD implementado:** AVX2/SSSE3/SSE4.1 para luma y croma 2x2 en x86_64; NEON `vld4q_u8`/pairwise para aarch64; fallback escalar idéntico. 425.49→753.45 Mpixel/s (1.77×) en 2560x1440. Tests bit-a-bit con RGBA/BGRA, stride y colas. La importación DMA-BUF/VA-API zero-copy sigue pendiente. |
| `crates/capture/src/lib.rs` — `SyntheticVideoSource::next_frame` | Ya no es la captura de producción; conservar como generador de tests. |
| `crates/capture/src/lib.rs` — `AudioMixer::mix` / `push_s16le` | Mezcla SIMD/NEON, ring buffers SPSC sin bloqueos, resampleo y compensación de deriva; hoy es escalar y el `VecDeque<i16>` copia muestras. |
| `crates/capture/src/linux/alsa.rs` — hilo de captura | Reutilizar buffers de lectura (`Vec` swap) en lugar de `data.clone()` truncado; evaluar `snd_pcm_readi` directo a ring compartido sin copia intermedia; compensar latencia hardware ALSA (100 ms configurados) si se exige sincronía labial. |
| `crates/encoder/src/lib.rs` — `SoftwareSession::encode_video` | Pool de frames y AVX2/SSE2/NEON para empaquetado raw; no aplica a compresión real. |
| `crates/stream/src/lib.rs` — `scale_rgba` | **Delegado a `liucast-video`** (`scale_frame` bilineal SIMD, `// TODO(opt-hw)`); siguiente paso: composición GPU/Vulkan/D3D11 con importación de texturas zero-copy. |
| `crates/video/src/scale.rs` — `scale_bilinear_into` / `scale_bicubic_into` / `scale_nearest_into` | **Bilineal actualizado:** `Compositor` reutiliza scratch `u16`; pase vertical contiguo facilita autovectorización y conserva Q8/rounding exactos. Oráculo independiente cubre Fill/Fit/Stretch, stride y reutilización. Las tablas de ejes siguen asignándose; SIMD explícito, bicúbico y GPU pendientes. |
| `crates/video/src/composite.rs` — `compose_rgba` / `compose_dual` / `Compositor` | Alocs por frame (`vec!` de canvas y scratch) en `compose_rgba`/`compose_dual`; el `Compositor` reutiliza buffers. Siguiente: pool de frames, DMA-BUF/VA-API surface import y shaders GPU con oráculo bit-exacto contra `compose_dual`. |
| `crates/video/src/simd/x86.rs` / `neon.rs` — `rgba_to_nv12_*` | Luma/croma SIMD bit-exacto implementado; pendientes kernels SIMD para `scale_*` y `apply_effects_plane` (Bayer/ruido) si el perfil lo justifica. |
| `crates/stream/src/lib.rs` — `MultiStream::broadcast` | Compartir payloads con `Arc`; colas acotadas lock-free/ring buffers. |
| `crates/capture/src/windows/dxgi.rs` — `AcquireNextFrame`/staging readback (`TODO(opt-hw)`) | La textura staging `D3D11_USAGE_STAGING` copia a CPU en cada frame (`CopyResource` + `Map`); el salto siguiente es D3D11 VideoProcessor/NV12 zero-copy (`ID3D11VideoContext::VideoProcessorBlt`) e importación de textura a VA-API/encoder sin `Map` por frame. |
| `crates/capture/src/wasapi_format.rs` — `convert_f32le_to_s16le` (`TODO(opt-hw)`) | Conversión F32→S16 escalar por muestra cuando el dispositivo no acepta `AUTOCONVERTPCM`; candidata a AVX2/SSE2 y NEON con dither opcional, manteniendo `i16` saturante exacto. |
| `crates/net/src/tls/trust.rs` — `load_system_roots` Windows | `CertEnumCertificatesInStore` es código frío por conexión; si se abren muchas sesiones, cachear el almacén parseado en memoria (sin persistir DER a disco). |

### Medición de estabilidad prolongada (v0.2.0, host Linux x64)

Entorno: mismo host Ryzen 9 6900HX + RX 6600M/680M, Linux x64, `--release`,
fuentes sintéticas *paced* (30 fps / bloques de 20 ms sobre reloj monotónico).

Comando 5 min dual: `record-live --video-source synthetic --audio-capture synthetic
--output target/stability-5min-16x9.mkv --dual-output target/stability-5min-9x16.mkv
--width 1280 --height 720 --fps 30 --bitrate 4000 --dual-width 720 --dual-height 1280
--dual-bitrate 4000 --audio-codec aac --duration-ms 300000`.

| Métrica (5 min dual 16:9+9:16, 720p@30, 4000 kbps, AAC) | Valor |
|---|---|
| Duración | 300.025 s (`elapsed_ms=300445`) |
| Paquetes vídeo / audio (por salida) | 9 002 / 14 067; keyframes 301 |
| Paquetes enviados / MKV | 23 069 / 156 654 046 bytes en ambos MKV |
| `capture_skipped` | 1 |
| Offset A/V inicial / final / deriva | 0 / -8 / **-8 ms** |
| Latencia vídeo | avg 3.35 ms, p95 3.74 ms, max 61.70 ms |
| Latencia audio | avg 66.85 ms, p95 66.85 ms |
| Escritura sink | p95 0.14 ms, max 6.98 ms |
| CPU | avg 51.5 %, max 131.9 % |
| GPU | avg 9.8 %, max 21.0 % |
| `drop_reasons` / resyncs / reconnects | todos 0 / 0 / 0 |
| RSS (start/peak/end) | 65 960 / 76 632 / 67 416 kB |
| VRAM (start/peak/end) | 1 370 816 512 / 1 387 728 896 / 1 352 462 336 B |
| `fps_effective` | 30.00 |
| `ffprobe` | ambos: h264 (1280x720 / 720x1280, 30/1) + aac 48000 Hz 2ch; 9 002 vídeo / 14 067 audio; tamaño 156 654 046 B; sin `duration` (Segment sin Duration en MKV streaming) |

Nota: `mkv_bytes` coincide en ambos porque el patrón sintético es ruido uniforme y
VA-API CBR rellena al mismo tamaño; dimensiones, hashes y bloques difieren.

UI headless (`ui --headless --mock --duration-ms`): 60 s → `events=1196,
snapshots=1196, rss 48 556→48 620 kB, recent_events=8`; 300 s en paralelo →
`events=5976, snapshots=5976, rss 48 652→48 716 kB, recent_events=8`. Módulos
mostrados: twitch Live, youtube Live, tiktok Contract, rtmp Live, srt Contract.

Pruebas de 15 s: 720p dual ok, 452/708 paquetes, 0 drops, deriva -13 ms, cpu 52.8 %;
1080p dual ok pero **fps_effective 21.72** (cpu 77.7 %), `capture_skipped=120`.

Logs: `target/stability-5min.log`, `target/stability-5min.out`,
`target/ui-stability-5min.log`, `target/ui-stability-5min.out`.

### Medición real de grabación local (10 s, host Linux)

Entorno: `AMD Ryzen 9 6900HX`, GPU AMD `Radeon RX 6600M` + `Radeon 680M`
(dos `gpu_busy_percent` en sysfs), KDE KWin Wayland con
`xdg-desktop-portal` ScreenCast, PipeWire `1.6.12`, ALSA `default`
(Onyx Producer 2-2), VA-API sobre `renderD*`, compilación `--release`.

Comando:
`target/release/liucast record-live --output target/live-10s-final.mkv --duration-ms 10000`

Resultado (`record-live: ok`):

| Métrica | Valor |
|---|---|
| Captura vídeo / formato | `wayland-portal` (portal ScreenCast + PipeWire), 2560x1440 @ 30 fps, `Bgra8` |
| Captura audio / formato | `alsa` PCM `default`, 48000 Hz estéreo `S16_LE` |
| Encoder vídeo / audio | VA-API H.264 CBR 6000 kbps, keyframe interval 30; PCM S16_LE passthrough |
| Duración / MKV | 10.086 s, 9 604 410 bytes; 302 paquetes vídeo, 1002 paquetes audio, 11 keyframes |
| Submuestreo de captura | `capture_skipped=1083` (monitor ~144 Hz reducido a 30 fps) |
| Salida `liucast-stream` | `packets_sent=1304`, `stream_bytes=9 573 570`; offset A/V inicial `-6 ms` |
| Latencia vídeo | avg 18.23 ms, p95 21.20 ms, max 90.01 ms (primer frame/arranque) |
| Latencia audio | avg 47.78 ms, p95 67.37 ms, max 71.00 ms |
| Escritura sink MKV | p95 0.10 ms, max 2.48 ms |
| CPU proceso | avg 75.5 %, max 192.8 % (tiempo CPU de todos los hilos / intervalo; puede superar 100 %) |
| GPU | avg 27.2 %, max 47.0 % (máximo `gpu_busy_percent` entre 2 tarjetas, muestreado cada 100 ms) |
| `drop_reasons` de `liucast-stream` | `queue_full=0`, `awaiting_keyframe=0`, `sink_failed=0`, `output_closed=0`, `total=0`; `resyncs=0`, `reconnects=0` |

Metodología y límites de la medición: latencia = desde el instante de callback
de captura PipeWire (vídeo) o inicio del buffer capturado en el hilo ALSA (audio)
hasta completar `PacketSink::send` en el worker de `liucast-stream` (incluye
conversión BGRx→NV12, VA-API, cola, muxado MKV y escritura a disco); no incluye
scanout del compositor, latencia de entrada hardware ALSA (100 ms configurados
en `snd_pcm_set_params`) ni jitter de VSync. La GPU se mide como máximo entre
tarjetas, no por proceso; `renderD*` no expone `gpu_busy_percent` por PID. La
prueba de 3 s con el mismo pipeline dio 92 paquetes vídeo, 302 audio y
`drop_reasons` todos 0; no se midió deriva A/V más allá de 10 s ni en sesiones
largas. La repetición de 10 s posterior a SIMD no arrancó por timeout del
portal (`Response` en `liucast_start`), por lo que no se afirma una mejora CPU
extremo a extremo; el antes/después SIMD corresponde a los microbenchmarks
reproducibles de la sección 3.

### P1 — muxers, transporte y replay

| Archivo / función | Trabajo recomendado |
|---|---|
| `crates/container/src/lib.rs` — `packetize_for_container` | Escaneo SIMD de start codes/ADTS y buffers reutilizables. |
| `crates/container/src/fmp4.rs` — `Fmp4Muxer::flush_fragment` / `write_packet` | `writev`, reutilizar buffers de muestra y escritura zero-copy de `mdat`; `sidx`/`mfra` para HLS/DASH. |
| `crates/mkv/src/lib.rs` — `MkvMuxer::write_frame_with_duration` | Reutilizar scratch buffers por cluster y `writev`; hoy un cluster por bloque con 3 allocs. |
| `crates/container/src/flv.rs` — `FlvMuxer::write_packet` | Scratch buffers y escritura por lotes de tags. |
| `crates/transport/src/lib.rs` — `send_rtmp_packet` | Serialización FLV/AMF y chunking con scratch buffers y `writev`. |
| `crates/replay/src/lib.rs` — `PacketRingBuffer::push` | Ring SPSC preasignado de `Arc<[u8]>` o segmentos mmap. |
| `crates/net/src/tls/*` | Ver tabla de primitivas TLS anterior; primero AES-GCM, luego SHA-NI/SHA2 y X25519. |
| `crates/auth/src/lib.rs` — `sha256::digest` | Puede compartir aceleración SHA-NI/ARMv8 con el módulo TLS manteniendo el escalar de referencia. |
| `crates/xtask/src/package.rs` — CRC32/SHA-256 del empaquetado | Solo es build-time y de decenas de MB; no es hot path de runtime. Si crece el binario, evaluar tablas CRC slicing-by-8 (Rust) antes que asm. |
| `crates/xtask/src/windows_dll.rs` — `command`/`parse_pe` | Parser PE mínimo en Rust puro (DOS/COFF/optional header, secciones y tabla de nombres exportados) para validar la DLL de Blood en `xtask windows-dll`; sin dependencias y con límites de tamaño/nombres. |
| `crates/xtask/src/main.rs` — `verify` | Sin hot path de runtime; ya incluye `blood/probe-win` en `check`/`test`/`lint`. |
| SRT / WHIP pendientes | SRT: ACK/NAK, pérdida, reloj y cifrado. WHIP: ICE, DTLS, SRTP y pacing. |

### P2 — widgets, hw-probe y primitivas heredadas

| Archivo / función | Trabajo recomendado |
|---|---|
| `crates/widget/src/lib.rs` — `EventBus::publish` | Payloads compartidos con `Arc`, cursores por suscriptor y ring lock-free. |
| `crates/widget/src/lib.rs` — `snap_rect` | Índice espacial y guías precalculadas. |
| `crates/hw-probe/src/lib.rs` — `detect_gpus`/`gpu_backends` | Construir el registro una vez por probe; el coste dominante actual es el smoke real, no sysfs. |
| `crates/codec/src/video.rs` — `video_config` | Escritores Exp-Golomb byte-aligned/SIMD solo si hay churn de headers. |
| `crates/codec/src/bitstream.rs` — `split_annex_b`, escape/unescape | Búsqueda SIMD de start codes y eliminación de copias. |
| `crates/mkv/src/lib.rs` — muxer/parser EBML | Clusters incrementales, índices/cues y varints SIMD. |
| `crates/encoding/src/{binary,base64,url,json}.rs` | Mantener los TODO existentes. |
| `crates/net`, `rtmp`, `sys`, `secrets`, `blood` | Buffering de red, AMF, CPUID/GPU, syscalls del llavero y FFI. |

## 4. Bugs sutiles, edge cases y deuda técnica

1. **VA-API H.264/H.265 es el único encoder de vídeo comprimido real.** Está
   limitado a Linux, H.264/H.265, CBR, `max_b_frames=0`, superficies NV12 y
   perfiles anunciados por el driver. `record-live` codifica vídeo H.264/H.265 y
   audio **AAC-LC** (por defecto) o PCM en MKV; Opus/FLAC no tienen encoder live
   (solo contrato/headers). La conversión BGRA/RGBA→NV12 usa AVX2/NEON con
   fallback escalar y tests de equivalencia; no se ha medido una hora a
   1080p60/1440p60 ni pérdida bajo carga sostenida (máximo medido: 5 min dual
   720p30 con 0 drops y deriva -8 ms; 1080p dual cae a ~21.7 fps).
2. **La verificación de perfiles es un smoke real, no una garantía sostenida.**
   `hw-probe` ejecuta 3 frames por perfil con dimensiones/fps/bitrate/keyframe
   reales y valida NAL; los marca `Verified` en host AMD. La caché conserva la
   validación por perfil; un cambio de selección no convierte en `Verified` un
   perfil no probado. Un fallo marca `ProbeFailed`; ausencia de backend deja
   `Unverified`.
3. **TLS es un subconjunto mínimo no auditado.** TLS 1.3/X25519/AES-128-GCM/
   SHA-256 con certificados P-256/RSA-SHA256 y roots del sistema pasa
   handshakes reales contra Twitch/Google en Linux (Windows carga el almacén
   `ROOT` vía `crypt32`, compilado pero sin ejecución nativa), pero no tiene
   auditoría criptográfica externa, TLS 1.2, HelloRetryRequest, resumption/PSK,
   0-RTT, OCSP/CRL, NameConstraints ni IDNA. AES-GCM y SHA-256 tienen rutas
   AES-NI/PCLMULQDQ/SHA-NI y ARMv8 AES/PMULL/SHA2 con fallback escalar y
   equivalencia probada; eso no sustituye una auditoría de seguridad. La
   verificación de certificados exige SAN (no acepta solo CN) y rechaza cadenas
   sin raíz. Fuera de Linux/Windows sigue fallando cerrado (`Unsupported`).
4. **Secretos y zeroización.** Tokens y claves siguen como `String`/`[u8]`
   ordinarios en memoria; se ocultan en `Debug` y se guardan en llavero, pero no
   hay `mlock`/zeroización. `auth-token` no imprime tokens, solo metadatos.
5. **RTMPS solo se probo contra ingest local de fixture.** `RtmpsSink` completa
   handshake/connect/publish y envia H.264/AAC de prueba sobre TLS autenticado
   con CA aislada (PROGRESO 24); el handshake de dos endpoints publicos pasa
   historicamente. Falta captura/encoder/decodificacion, puente UI, ACK/reconexion
   sostenida y proveedores. SRT/WHIP no transportan medios reales validados
   extremo a extremo. Nunca habilitar `test-support` para produccion.
6. **Captura nativa Linux parcial; Windows sin sesión nativa.** `WaylandPortal`
   + PipeWire y `Alsa` funcionan en el host; `PipeWire` directo requiere un nodo
   explícito y `DrmKms` es un fallback limitado a framebuffer primario lineal
   8-bit con DRM master (bajo KWin Wayland `GETFB2` devuelve handles 0 y falla
   explícito). El portal depende de `xdg-desktop-portal` y del consentimiento
   del compositor (en el host KDE autoseleccionó el monitor; no se probó
   selección interactiva ni otros compositores). La captura PipeWire copia cada
   frame a CPU y no importa DMA-BUF; V4L2 no tiene sesión. En Windows,
   `dxgi` (Desktop Duplication) y `wasapi` (loopback/micrófono) son `Live`
   compilados para x64/ARM64, con staging BGRA→CPU y PCM S16/F32→S16, pero no
   se ejecutaron nativamente; WGC queda como contrato (`Detected`).
   `record-live` solo existe en Linux y requiere VA-API + ALSA.
7. **Blood Windows: DLL real compilada, sin ejecución nativa.** El callback
   `liucast_host_emit` impide enlazar la DLL con el paquete `blood/probe`; para
   Windows existe `blood/probe-win` (solo `liucast_blood_probe_pure`, sin
   importaciones de host) y `crates/blood/build.rs` produce
   `liucast_blood_probe.dll` para x64/ARM64 si encuentra `LIB` o el caché de
   cargo-xwin, copiándola junto al `.exe`. Si faltan esas librerías, avisa y
   activa `blood_skip_build` (no falla). `xtask package` pide
   `LIOCAST_BLOOD_SKIP_BUILD=0` en los `.exe` y incluye la DLL cuando el
   toolchain y las librerías MSVC están presentes. El único flag de omisión
   es `LIOCAST_BLOOD_SKIP_BUILD` y su valor se valida.
8. **Empaquetado dependiente de toolchains de build.** `xtask package` usa
   `cargo-xwin` para PE Windows fuera de Windows y `rust-lld` para musl ARM64;
   no genera `.deb` con compresor deflate (gzip stored es válido y determinista).
   Los `.exe` empaquetados piden el runtime Blood real. Si faltan `LIB` o el
   caché de cargo-xwin, el build avisa y el ejecutable informa Blood no
   disponible. El workflow instala Blood y `cargo-xwin`, así que un entorno
   sin red/toolchain debe aportar binarios mediante `LIOCAST_PACKAGE_*` o
   ejecutar en Windows.
9. **TikTok requiere aprobación.** El conector no presupone acceso público;
   exige URL/clave de ingest y acciones de confirmación. Los demás conectores
   validan offline y no realizan llamadas de red.
10. **FLV limitado a H.264/AAC.** No se etiqueta Opus/FLAC/H.265/AV1 como FLV
    estándar; fMP4 sí cubre esas familias a nivel de contenedor.
11. **MKV/fMP4 sin metadatos de búsqueda.** MKV no escribe `Duration`/`Cues`/`SeekHead`
    (Segment unknown-size, clusters inmediatos, parser tolerante a cortes); `parse_mkv`
    no es un demuxer general. fMP4 fragmenta por keyframes con `flush_fragment` y
    `parse_fmp4` tolera cortes, pero no emite `sidx`/`mfra` ni hay todavía índice
    para HLS/DASH.
12. **FPS/resolución no convierten contenido.** Multistream entrega paquetes y
    `scale_rgba` escala RGBA, pero no hay conversión de frame rate ni resampleo.
13. **Backpressure solo descarta lo nuevo.** Cola acotada por salida; no hay
    política global de recuperación más allá de `DropOldest`/resync.
14. **Mezclador básico.** Sin resampleo explícito, compensación de reloj de
    dispositivo ni mezcla de formatos; ALSA usa `soft_resample=1` y latencia de
    100 ms, y el `AudioMixer` copia muestras a `VecDeque<i16>`. El mute descarta
    muestras pendientes. La sincronía A/V se ancla por `Instant` de captura y no
    compensa la latencia hardware de entrada ALSA.
15. **Vídeo CPU y escalado escalar.** `crates/video` implementa color
    BT.709/2020, Bayer/ruido, blend premultiplicado, NV12 y composición
    16:9+9:16 determinista con SIMD bit-exacto en blend/NV12 (AVX2/SSE4.1/NEON),
    pero `scale_nearest/bilinear/bicubic` son escalares y asignan un `Vec`
    intermedio por llamada; `compose_rgba`/`compose_dual` asignan canvas nuevos
    por frame (`Compositor` reutiliza buffers). No hay composición GPU, import
    DMA-BUF ni formato 10-bit/P010; NEON solo se compiló/validó con `cargo check`
    en aarch64 (no se ejecutó en el host x64).
15. **Fallback solo considera backends `Live`.** `Detected`/`Contract` no son
    sustitutos de un encoder real.
16. **UI interactiva solo validada en X11/XWayland Linux.** Las ventanas X11
    (`dlopen libX11.so.6`, probada bajo XWayland) y Win32 (compilada en la matriz,
    sin ejecución nativa) dibujan un renderer software retro 960x540 con
    interacción de puntero (drag/resize/snap/click), pestañas
    `ESCENAS`/`CAPAS`/`AGREGAR`, modal `CFG`, vista de nodos, mezclador y
    grabación MKV real en hilo aparte; no hay Wayland nativo ni renderer GPU.
    `ui --headless --duration-ms` cubre estabilidad sin display. Los módulos
    `tiktok` y `srt` siguen en `Contract`; `twitch`/`youtube`/`rtmp` figuran
    `Live` pero chat y publish real no están validados. En el host se observaron
    cierres inesperados de la ventana que motivaron la instrumentación
    `LIOCAST_LOG`; queda pendiente una segunda pasada de QA visual tras los
    últimos parches.
17. **Replay en memoria.** Ring copia payloads, sin spool a disco ni reparación
    de GOPs.
18. **Validación cruzada incompleta.** Los cuatro objetivos compilan y pasan
    clippy, pero no se ejecutaron binarios ARM64/Windows ni drivers/APIs
    Windows (TLS `crypt32`, DXGI, WASAPI, DLL Blood solo se verificaron por
    compilación/enlace). El módulo de captura Linux (`libpipewire`, `libdbus`,
    `libasound`, DRM ioctls) solo se compila/ejecuta en Linux. El paquete ARM64
    musl no se ejecutó en hardware ARM64 y `record-live` no se probó en
    Wayland/portal distinto de KDE ni con hardware ALSA distinto del host.
19. **Preflight no prueba audio encoder ni publish.** Verifica VA-API H.264 con
    smoke real, captura PipeWire/ALSA `Live`, TLS 1.3 real contra `rtmps://`, y
    credencial de plataforma en llavero; sigue rechazando `rtmp://` porque el
    check TLS no aplica. `preflight` no codifica audio: la configuración de la
    plataforma exige AAC-LC, que existe como encoder (`liucast-codec`) y en
    `record-live`, pero no está probado dentro de `preflight` ni existe
    subcomando CLI para guardar la clave de stream (solo
    `PlatformCredentialStore` API y `auth-token` para OAuth). El test de
    reconexión usa sinks falsos, no un ingest RTMP real.
20. **Política RAW/sintético con matices.** `OutputConfig.allow_synthetic` y
    `--allow-synthetic` son flags de prueba; RTMP/RTMPS siguen rechazando RAW
    por protocolo incluso con el flag. El bloqueo runtime de `liucast-stream`
    solo detecta paquetes `VideoCodec::RawRgba`; captura sintética codificada a
    H.264 debe marcarse con `StudioController::set_synthetic_source(true)` para
    quedar bloqueada fuera de tests.
21. **Legado excluido, no eliminado.** `legacy/` conserva C/GStreamer/GTK del
    prototipo anterior y no forma parte del workspace ni de la verificación.
22. **Chat de plataformas sin sesión real validada.** `twitch_chat`,
    `youtube_chat` y `tiktok_bridge` se probaron con servidores/transportes
    simulados deterministas dentro de `xtask verify`; no se ejecutó una sesión
    autenticada real contra Twitch IRC/EventSub ni contra
    `liveChatMessages.list`. Requiere token OAuth con scopes de chat y, para
    YouTube, un `liveChatId` (el auto-descubrimiento del live activo no se
    implementó). El `TikTokBridgeServer` es un puente local no oficial, no
    soporte de la API de TikTok Live.
23. **Estabilidad y fuzzing limitados.** La prueba sostenida máxima fue de 5 min
    dual 720p30 (no 1 h ni 1080p60); el 1080p dual cae a ~21.7 fps por composición
    CPU. El fuzzing es determinista con LCG propio (sin `cargo-fuzz`/libFuzzer por
    la restricción de dependencias) y cubre parsers clave (MKV, fMP4 `trun`, AMF0,
    chunk/URL RTMP, TLS records/handshake/AES-GCM/DER/curvas/RSA/X.509), no toda
    la superficie. Los fixings asociados (`trun` con `checked_div`, `MAX_AMF_DEPTH=32`,
    `MAX_PEER_CHUNK_SIZE=16 MiB`) están en `CHANGELOG.md`.
24. **AAC-LC interno con calidad limitada.** Un `global_gain`/factor de escala por
    canal, sin modelo psicoacústico ni M/S y solo bloques largos; el ruido blanco
    reconstruye con SNR bajo (material tonal aceptable según README). MDCT escalar
    `f64`. No sustituye a un encoder AAC auditado para producción.
25. **Cierre de fase v0.2.0 (cerrado).** El tag `v0.2.0` está empujado a
    `origin`; `.github/workflows/release.yml` ejecuta verify/matrix/package y
    publica el release `LiuCast v0.2.0` con los cuatro artefactos
    `liucast_0.2.0_*.deb`/`.exe` y `SHA256SUMS.txt` mediante `gh release`
    (`permissions: contents: write`). `xtask package` local reproduce los
    mismos cuatro artefactos y sumas; `web/` publica los enlaces a
    `releases/download/v0.2.0/` (verificado con `bun test`, 30/30).
26. **Modelo de grafo tipado (fase de pulido, posterior a v0.2.0).**
    `crates/graph` amplía el modelo con payloads tipados y tabla
    `DECLARED_CONVERSIONS`, conversiones explícitas resueltas por
    `resolve_conversion`, `GraphError::{IncompatiblePayloads, FeedbackNotControl}`,
    `EdgeKind::{Forward, Feedback}` (feedback solo de `ControlSignal`, fuera del
    orden topológico y de la alcanzabilidad), subgrafos compuestos
    (`Subgraph::{inputs, outputs, params}`, `set_subgraph_param`, preset
    `CANAL 9:16`) y plan degradado (`plan`/`plan_with_availability`,
    `NodeAvailability::{Live,Contract,Unavailable}`, `DegradeReason::SourceInactive`,
    `port_statuses` con `PortStatus::{Connected, Fallback, Missing}`). El JSON
    v1 sigue siendo `schema_version = 1` con campos aditivos y compatible con el
    JSON v1 anterior. La validación de `Graph::validate` es estricta (exige todas
    las entradas requeridas, incluidas las de nodos `Contract`/`Unavailable`); la
    degradación no invalida el grafo y se consulta con `plan()`. **Parcialmente
    resuelto en la fase de plan por ramas:** `compile_with_availability` ya
    compila un `BranchPlan` por rama con `[B][M][S]` y `GraphRunner` expone
    métricas por nodo; **sigue siendo contrato** el scheduler de medios con
    presupuestos y la ejecución real de las conversiones en el motor (los kernels
    viven en `liucast-video`/`liucast-audio`, no en `liucast-graph`). Los tests
    nuevos aíslan la disponibilidad con `plan_with_availability`; `plan()` real
    depende del host (TikTok `Contract`, MKV/RTMP/Twitch/YouTube `Live` según
    transporte/plataforma).
27. **Plan por ramas, flags `[B][M][S]` y degradación 9:16 (fase actual).**
    `liucast-graph` añade `BranchPlan`/`Branch`/`BranchMetrics`,
    `BranchDropPolicy`, `DegradeReason::{Bypassed, Muted, NotSolo}` con
    `label_es()`, `GraphRunner` y `DropKind`/`NodeDropCounters`/`NodeMetrics`;
    `StudioController` guarda `graph_plan`/`graph_runner` y publica
    `TelemetrySnapshot.graph`; `liucast-ui-core`/`liucast-ui`/`app` exponen
    `ToggleNodeBypass/Mute/Solo` (botones `B/M/S` bajo cada nodo en la vista
    Nodos) y `record-live` acepta `--bypass-node/--mute-node/--solo-node`.
    Límites conocidos:
    - **`DropOldest` + resync IDR** está implementado y probado en
      `liucast-stream` para salidas externas; las grabaciones locales MKV usan
      `DropPolicy::DropNewest` porque `validate_recorded_mkv` exige contabilidad
      exacta de bloques (documentado junto a `output_config.drop_policy` en
      `record_live.rs`). El `BranchDropPolicy::DropOldestResyncKeyframe` del
      grafo es el contrato para cuando el motor ejecute salidas externas.
    - El carril 9:16 (nodo 6) se modela como salida local `TIKTOK 9:16` y se
      compila con oráculo `NodeAvailability::Live` en `record_live` (la
      disponibilidad real de TikTok es `Contract`); si el plan lo inactiva o
      falla en runtime, la grabación 16:9 continúa y el mensaje final lo reporta.
    - Los tests de `record_live` cubren parser de flags, gate del grafo y
      degradación real del carril 9:16 con un `PortraitVideoLane` que falla en
      `encode_video`; la degradación por broadcast/validación usa el mismo
      camino `portrait_error` pero no tiene test dedicado.
    - `toggle_node_*` en `StudioController` también alterna su copia del grafo;
      la UI solo muta su propia copia y llama `set_graph` para evitar dobles
      toggles.
28. **Hot-swap atómico, `.lcg` y presets (fase de fiabilidad de producción).**
    `liucast-graph` añade `LCG_HEADER = "LIUCAST-GRAPH"`, `LCG_VERSION = 2`,
    `PRESETS = ["16:9-twitch", "dual-16x9-9x16", "local-mkv-1min"]`,
    `Graph::preset(name)`/`GraphError::UnknownPreset`, `preset_16_9_twitch()` y
    `preset_dual_16x9_9x16()`, `Graph::to_lcg()`/`Graph::from_lcg()` (cabecera
    `LIUCAST-GRAPH 2` + JSON canónico `schema_version = 1`; migración
    transparente del JSON v1 sin cabecera; versión desconocida →
    `SchemaVersion(N)`) y `GraphRunner::new_carrying(plan, previous)` (conserva
    contadores por `node_id` y `seq`; ids nuevos a 0). `StudioController`
    incorpora `hot_swap_graph` (compila el candidato antes de mutar; rollback
    atómico; no toca `active`, encoder ni `frame_seq`) y `apply_graph_edit`;
    `set_graph`/`recompile_graph`/`toggle_node_{bypass,mute,solo}` pasan por el
    camino atómico sobre una copia candidata. CLI: `liucast graph
    list-presets|preset NAME --output PATH|validate PATH|migrate IN [--output
    OUT]`; `record-live --graph PATH.lcg` (debe conservar nodos 4 y 6).
    UI: `UiCoreEvent::ApplyGraphPresetByName(String)` y
    `UiCoreSnapshot.graph_presets`. Límites conocidos:
    - El `.lcg` exige versión exactamente 2; no hay tabla de migraciones
      intermedias (v2 es la primera versión con cabecera; JSON v1 se acepta sin
      cabecera). El JSON interno sigue siendo `schema_version = 1`, no cambia.
    - `hot_swap_graph` recompila con el oráculo guardado en el controlador
      (`StudioController::new` usa la disponibilidad real del host vía
      `node_availability`; `with_availability(.., nominal_availability)` existe
      para tests y previews offline deterministas). En `record-live` el gate
      sigue usando `--graph` + `compile_with_availability(Live)` para el carril
      9:16 local (TikTok sigue `Contract` en el host).
    - `liucast_graph::nominal_availability` es el oráculo determinista del
      contrato de plataforma (captura/filtros/widgets y MKV/fMP4/RTMP/Twitch/
      YouTube `Live`; TikTok/SRT/WHIP `Contract`; RTMPS `Live` solo en Linux).
      Los tests que antes asumían portal/ALSA del host usan
      `plan_with_availability`/`compile_with_availability`/
      `port_statuses_with_availability` con ese oráculo, de modo que la suite
      pasa igual en un runner de CI sin Wayland/ALSA/DRM. Producción sigue
      usando `node_availability`.
    - `record-live --graph` no verifica que el grafo cargado conserve los nodos
      4/6 antes de compilar: si faltan, el gate falla reportando que la rama
      16:9 no está activa (mensaje `grafo: la rama de grabacion 16:9 (nodo 4)
      no esta activa: ...`).
    - Los tests de caos usan sinks falsos (`CollectSink`/`FailingSink`) sin red
      ni encoder VA-API real; el cambio de resolución de entrada se prueba en
      `encode_video` RAW de `StudioController`, no en captura real.
29. **Oráculo de disponibilidad determinista y CI (fase 41).**
    `liucast-graph::nominal_availability(kind)` y
    `Graph::port_statuses_with_availability`; `StudioController::with_availability`
    guarda el oráculo con el que compila `new`/`hot_swap_graph`;
    `crates/app/tests/reconnect_mkv.rs` registra el `Instant` del intento de
    reconexión antes de publicar el contador (elimina la carrera que hacía
    intermitente el test de backoff). Verificado con el entorno CI simulado
    (`env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS -u XDG_RUNTIME_DIR -u
    DISPLAY XDG_RUNTIME_DIR=/tmp/empty-runtime`): `cargo test --workspace --
    --test-threads=1` PASS, `xtask verify` PASS y `xtask matrix` 4/4 PASS.
30. **Viewport adaptable y monitor de previsualización en vivo (fase 42).**
    - **Viewport:** `liucast-ui` pasa a base `1280x720` (`WIDE_WIDTH`,
      `WIDE_HEIGHT`) con `MIN 960x540` y `MAX 3840x2160`, `Layout`/`layout_for`
      y `render_ui_sized`; el tamaño compacto `960x540` conserva exactamente
      las coordenadas históricas de los tests. `native/x11.rs` crea la ventana
      a 1280x720 con `PMinSize` 960x540 y rehace la imagen en `ConfigureEvent`;
      `native/win32.rs` atiende `WM_SIZE`; el modo headless no cambia.
      `[GRABAR]` (MKV/fMP4 local, 1 clic, sin login) sigue separado de
      `[EMITIR]` (`can_emit` ya no depende de `recording`).
    - **Monitor dual:** `draw_rapido_center` pinta en wide un monitor 16:9
      grande y un visor 9:16 (~30 %) con `PREVIA 16:9`/`PROGRAMA 9:16`/`PREVIA
      9:16`, zonas seguras y solo el visor editable publica `Widget`/`Grip`.
      `draw_preview_monitor` hace blit nearest del último frame real (`Real`),
      patrón dither etiquetado (`Mock`) o `SIN SENAL` (`None`). Se corrige el
      orden de pintado: `paint_monitor` rellena `CANVAS_BG`+outline, dibuja el
      preview y aplica solo la zona segura (`paint_canvas_safe_area`, separada
      de `paint_canvas_frame`), sin que el marco borre el frame.
    - **Preview real:** `liucast-ui-core` añade `PreviewSource`,
      `PreviewSlot`, `PreviewState` (`PreviewSlot`/`PreviewState` reutilizados
      por el renderer), `CANVAS_LANDSCAPE=1`/`CANVAS_PORTRAIT=2`,
      `PREVIEW_MAX_*` y `UiCore::{set_preview_frame, clear_preview, preview,
      set_node_thumbnail, node_thumbnail}`. `UiSnapshot` expone `preview` y
      `node_thumbnails`.
    - **Pipeline→UI:** `record_live::PreviewSink` (por `Arc`) con
      `publish_frame` (downscale nearest `downscale_frame_to_rgb` para
      `Rgba8`/`Bgra8`/`Nv12`/`Yuv420p` a 160x90 y 90x160, throttle 500 ms,
      swap de buffers), `publish_audio` (barras en nodo 2) y
      `take_latest() -> PreviewUpdate`; `RecordLiveHandle::preview()`; la UI
      (`UiRecording::poll`, Linux) drena cada ~100 ms y aplica
      `set_preview_frame`/`set_node_thumbnail`; al terminar y en `shutdown`
      limpia `preview` y llama `clear_preview`. `run_pipeline` conserva su
      firma delegando en `run_pipeline_with_preview`.
    - **Thumbnails por nodo:** `liucast-graph::NodeThumbnail{seq,width,height,
      pixels}` (máx. 12x10, `new()->Option`, `pixel_at()->Option`),
      `GraphRunner::{record_thumbnail, thumbnail, thumbnails}`; el hot-swap
      conserva los thumbnails de los nodos que sobreviven;
      `StudioController::{record_node_thumbnail, graph_thumbnails}` y
      reexportación `liucast_control::NodeThumbnail`. `draw_node_thumbnail`
      hace blit puro de la miniatura cacheada (sin outline) o cae al bitmap
      estático.
    - **Verificación:** `xtask verify` PASS, `xtask matrix` 4/4 PASS (-D
      warnings, aviso esperado de DLL Blood en Windows cross) y CI simulada
      `cargo test --workspace -- --test-threads=1` → 526 passed, 0 failed, 11
      ignored. Tests nuevos: `wide_layout_1280x720_paints_hits_and_monitors`,
      `preview_monitor_blits_real_frame_and_labels_mock`,
      `node_thumbnails_override_static_bitmap`,
      `canvas_switch_16_9_and_9_16_updates_editable_monitor`,
      `resize_keeps_hitmap_coherent` (ui), `preview_sink_downscales_all_pixel_formats_and_swaps_buffers`,
      `preview_sink_publishes_audio_bars_for_the_microphone_node`
      (record_live). Límites: el preview solo se alimenta en Linux desde
      `record-live`/UI; en Windows el canvas wide pinta ver/mock, sin captura
      en vivo; no se añadió prueba de fps del renderer wide.
28. **Panel izquierdo modular + inspector contextual completo (fase actual).**
    `liucast-ui-core` añade `NodeParams` (`value_for`/`set_value`/`step_control`
    /`toggle_control`/`cycle_control` con clamps), labels públicos en español
    (`format_label`, `scale_label`, `colorspace_label`, `range_label`,
    `bayer_label`, `color_label`, `codec_label`), `InspectorControl::{kind,
    step,param_key,label_es}` e `inspector_rows(kind)` (filas completas por
    tipo de nodo: entradas `PANTALLA`/`PIPEWIRE`/`CAMARA`/`DRM`, audio
    `ALSA`/`MIC`/`SISTEMA`, filtros `COLOR`/`TRAMA`, widgets `CHAT`/`ALERTA`/
    `DONAC`/`METRIC`/`TEXTO`/`IMAGEN`/`CAMARA` y salidas `MKV`/`TWITCH`/
    `YOUTUBE`/`TIKTOK`/`RTMP`/`SRT`), `NodeInspector.{kind,rows}`, edición
    atómica `commit_node_param` vía `StudioController::set_node_param`
    (`Ok(false)` si el grafo rechaza, sin `Err`), handlers
    `node_param_step/toggle/cycle/text_focus/trigger`, y CRUD de escenas
    (`create_scene`, `duplicate_scene`, `begin_rename_scene`,
    `scene_rename_char/backspace/commit`) y vínculo capa↔nodo
    (`link_layer_node`/`unlink_layer_node`). `liucast-ui` añade 13 `UiEvent`
    nuevos y `scene_rename`/`inspector_focus_control` en `UiSnapshot`.
    `native/mod.rs`: `NODE_PALETTE` (16 nodos), paleta 2 columnas, rejilla
    `NODOS:`, ESCENAS `[+]`/`[D]`/`[R]` con campo de renombrado, CAPAS botón
    `N` (`N{node}`/`N-`), `UiHit::{InspectorRow,AddNode,SceneAdd,SceneDup,
    SceneRename,LayerLink}` y `draw_node_inspector` pinta las filas extendidas
    (Step/Toggle/Cycle/Text/Trigger) con valores reales (`%`, `dB`, `{w}x{h}`,
    `fps`, `deg`, `SI/NO`, `x{n}`, `{}k`, `{}f`, `OK/PEND`). `interaction.rs`
    añade `Key::Enter`, `scene_renaming`, `sync_flags` de 3 argumentos y los
    brazos de todos los hits nuevos; `x11.rs`/`win32.rs` pasan
    `scene_rename.is_some()`; `app/src/main.rs` enruta los 13 eventos.
    - **Verificación:** `xtask verify` PASS, `xtask matrix` 4/4 PASS (-D
      warnings), CI simulada 546 passed / 0 failed / 12 ignored. Tests nuevos:
      `ui-core` 7, `ui` 5 + `dump_ui_bmps_for_visual_review` (`#[ignore]`),
      `interaction` 1 (`scene_renaming_owns_characters_and_enter_commits`).
      Lints corregidos: `needless_return`, `unnecessary_get_then_check`.
      Límites: no hay test visual automatizado (solo BMPs manuales); las
      filas del inspector dependen de `inspector_rows(kind)` y su valor se
      formatea en la UI; `LinkLayerNode` vincula la capa seleccionada al nodo
      seleccionado (`selected_node`) y no crea nodos nuevos.
31. **Mezclador MASTER/SOLO/ganancia, telemetría de memoria y métricas de
    grabación en vivo (fase 44).**
    - **Mezclador:** `liucast-ui-core` añade `AudioChannel::{Mic,System,Master}`
      (`label_es()` → `MIC`/`SISTEMA`/`MASTER`), `UiCoreEvent::{ToggleSolo,
      ChannelGainDelta}`, `UiCore::{set_solo,toggle_solo,adjust_gain,
      set_audio_level}`; el snapshot expone `master_muted`, `master_solo`,
      `master_gain_db`, `master_level`, `rss_kb`, `vram_used_bytes` y
      `vram_total_bytes`. El nivel de `MASTER` se deriva de los canales
      audibles y su mute silencia todos. `liucast-ui` pinta el mezclador de 3
      filas con 8 segmentos por nivel real, `[MUTE]`, `[SOLO]` y `-/+` de
      ganancia (`UiHit::{MuteMaster,Solo,GainDown,GainUp}`); la barra inferior
      añade `telemetry_memory_line()` (`RSS`/`VRAM`).
    - **Muestreo de sistema:** `crates/sys/src/lib.rs` añade `rss_kb()`
      (`VmRSS` de `/proc/self/status`) y `vram_used_total_bytes()` (mayor
      `card*/device/mem_info_vram_used/total` en sysfs), ambos `None` fuera de
      Linux; `app/src/main.rs` los muestrea a 1 Hz (`sample_system_telemetry`)
      y `hardware_status` incluye `vendor:device`.
    - **Métricas de grabación en vivo:** `RecordingMetrics{fps, bytes_written,
      packets_dropped, bitrate_bps, encoder}` (`is_active()`),
      `UiCore::{set_recording_metrics, clear_recording_metrics}`;
      `PreviewSink::{record_encoded_frame, frames_encoded, set_encoder,
      publish_live_metrics}` y `PreviewUpdate.metrics`. El bucle de muestreo de
      `record_live.rs` calcula cada 1 s fps medido, bytes del `PacketRecorder`,
      delta de bitrate y `packets_dropped` de `output_stats(1)`, con etiqueta
      de encoder (`VAAPI`); `telemetry_line` usa las métricas locales mientras
      `recording && local.is_active()` (si no, `--`).
    - **Throttle de logs:** `crates/capture/src/linux/{alsa,pipewire}.rs` y
      `windows/{dxgi,wasapi}.rs` avisan de cola llena solo en el primer
      descarte y cada 120 (`dropped_total=`), evitando inundar `LIOCAST_LOG` a
      bajo fps.
    - **Cancelación conserva MKV:** `RecordLiveHandle::start` valida el MKV con
      `parse_mkv`; si hay ≥ 2 bloques devuelve `Ok("grabacion guardada: <ruta>
      (<MB> MB) | aviso: <error>")` + `warn`; si no hay MKV usable, `Err`.
    - **Idioma y textos:** `transport::protocol_statuses()` y los módulos
      `ui-core/modules/*` pasan a español; `wrap_words()` parte las tarjetas
      `SALIDAS` por palabras (máx 3 líneas, sin cortar palabras) con
      `MODULE_H = 60`; `node_type_label_es()` para etiquetas de tipo de nodo.
    - **Tests nuevos (9):**
      `recording_metrics_publish_live_samples_and_clear_on_stop`,
      `master_bus_derives_level_and_solo_and_gain_clamp`,
      `system_telemetry_stores_rss_and_vram_samples` (`ui-core`),
      `rss_and_vram_samples_are_sane_when_available` (`sys`),
      `mixer_meters_reflect_real_levels_and_telemetry_reports_memory`,
      `telemetry_line_uses_live_local_metrics_while_recording`,
      `module_detail_wraps_at_word_boundaries_without_cutting_words` (`ui`),
      `preview_sink_exposes_mic_peak_even_when_thumbnail_is_throttled`,
      `preview_sink_publishes_live_recording_metrics_with_encoder_label`
      (`app`).
    - **Deuda honesta:** `SISTEMA` sigue en `0.0` hasta que exista captura del
      monitor sink (`// TODO(opt-hw)` en `PreviewSink::system_peak_bits`); los
      vúmetros se refrescan a ~10 Hz y la telemetría a 1 Hz; `rss_kb()` lee
      `/proc/self/status` con alloc por muestra y `vram_used_total_bytes()`
      escanea `/sys/class/drm` en cada llamada (ambos con `// TODO(opt-hw)`
      para cachear fd/tarjeta); el build debug a 2560x1440 no alcanza tiempo
      real en grabación (usar `--release`); no hay test visual automatizado
      del mezclador (la evidencia es el QA manual con OCR).
32. **LUT 1D/3D, chroma/luma key, espacios de color y `FilterChain` (fase 45).**
    - **LUT:** `crates/video/src/lut.rs` (`parse_cube`, `Lut`, `LutSpace`,
      `apply_lut_frame`, `apply_lut_frame_with_effects`, `LutCache`);
      interpolación tetraédrica o trilinear, intensidad 0–100 %, clamp de rango y
      rechazo de tamaños/NaN/Inf inválidos.
    - **Key:** `crates/video/src/key.rs` (`ChromaKeyConfig`, `LumaKeyConfig`,
      `apply_chroma_key`, `premultiply_keyed_frame`, `solid_frame`);
      `FilterChain::flatten_keyed` aplana el alpha keyed a negro opaco antes de
      NV12 para no dejar halos en 16:9/9:16.
    - **Color/formatos:** `crates/video/src/color.rs` (`BT709_LIMITED`/
      `BT709_FULL`/`BT2020_LIMITED`/`BT2020_FULL`, `TransferFunction::{Sdr,Pq,Hlg}`),
      `crates/codec::color::VideoColorInfo` + `*_config_with_color` en SPS
      H.264/H.265/AV1; `crates/video/src/pixel.rs` (`expand_padding_byte`,
      `rgba_to_p010`, `p010_to_nv12`).
    - **`record-live`:** `FilterChain`/`LutStage` y los flags `--lut*`,
      `--chroma-key`, `--key-*`, `--luma-key`, `--luma-threshold`, `--transfer`,
      `--colorspace`, `--range`, `--dither`, `--noise`, `--bayer`; precedencia
      CLI > parámetros de nodos `LUT`/`CHROMA KEY`/`COLOR/TRAMA` > defaults;
      degradación honesta en frames no 4-byte con un `warn` único.
    - **Grafo/UI:** `FilterKind::{Lut,ChromaKey}`, `GraphNode::param`/
      `Graph::{node_param,set_node_param}` (valor acotado a 128 bytes),
      `NodeParams` con 24 claves nuevas de color/LUT/key, controles en el
      inspector, `ChromeState` en el snapshot y `recording_filter_arguments`
      en `crates/app/src/main.rs` para pasar los nodos activos a `record-live`.
    - **Verificación (2026-12-29):** `xtask verify` PASS (`self-test: ok (2
      tracks, 8 blocks, 20844 bytes)`, Blood `check/test/lint` OK),
      `xtask matrix` 4/4 PASS (`-D warnings`), CI simulada 603 passed / 0 failed /
      12 ignored; prueba release real `record-live --video-source synthetic
      --width 640 --height 360 --audio-capture synthetic --duration-ms 3000`
      con `.cube` identidad, `--chroma-key green`, `--transfer pq`,
      `--colorspace bt2020`, `--range completo`, `--dither si --noise si
      --bayer 8x8`, `--lut-order despues`: ok, drift -39 ms, 91 paquetes;
      `ffprobe`: `h264 640x360 yuvj420p color_range=pc color_space=bt2020nc
      color_transfer=smpte2084`, audio `aac 48000/2`; `ffmpeg -f null -` exit 0.
      Prueba dual 16:9+9:16 con todos los filtros: ok, 231330 + 192164 bytes,
      drift -9 ms.
    - **Deuda honesta:** `P010`/10-bit real en VA-API `Unsupported`; HDR real
      sin tone mapping (solo etiquetado PQ/HLG); `NoiseConfig` sin intensidad en
      `record-live`; `lut_compare`, garbage matte y `luma_key.invert` no se
      exponen en parser/UI; `--lut-space log` es una aproximación
      (`powf(2.2)*1.2`); `Graph::set_node_param` limita valores a 128 bytes
      (rutas LUT largas se rechazan); el build debug a 640x360 con filtros cae a
      ~5 fps y puede superar el límite de deriva de 100 ms (usar `--release`);
      los filters corren en el hilo `video_worker` (pool/hilo dedicado por rama
      sigue pendiente, ver §3).
