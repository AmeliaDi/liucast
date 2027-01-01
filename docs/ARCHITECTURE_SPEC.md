# Especificación de arquitectura de LiuCast

> Documento técnico cerrado para que LiuCast supere a OBS/Streamlabs.
> Fecha: 2026-12-28 · Versión del workspace: 0.2.0 · Estado: vigente.
> Referencias: `docs/blood-rust-boundary.md` (frontera FFI Blood↔Rust),
> `HANDOFF_OPT.md` en la raíz del repositorio (matriz de verificación, hot paths
> y ~50 `TODO(opt-hw)`), `README.md` (rutas funcionales).

## 0. Alcance, regla de stack y convención de estados

LiuCast es una aplicación de streaming y grabación escrita **únicamente en
Blood 0.0.23, Rust y Assembly**, sin dependencias externas de terceros. Todo lo
que necesite un contenedor, protocolo, codec, parser, handshake o utilidad de
sistema se implementa dentro del workspace (`crates/*`, `blood/*`). Las rutas
del sistema operativo (`libva`, `libpipewire`, `libdbus`, `libasound`, `libX11`,
DLLs de Windows) se cargan dinámicamente desde la capa HAL/OS, nunca se enlazan
como dependencias de build. `legacy/` (C/GStreamer/GTK) está fuera del workspace
y no forma parte de esta especificación.

Este documento distingue siempre tres niveles:

| Etiqueta | Significado |
|---|---|
| **Implementado** | Existe código real en el workspace, probado por `xtask verify` y/o ejecutado en host Linux x64. |
| **Contrato** | Existen tipos/estructuras/validaciones reales (p. ej. `SrtHandshake`, `WhipClient`, `OpusEncoderConfig`) pero la sesión o el bitstream no existe; el camino vivo falla explícitamente (`ContractOnly`/`Unsupported`) o se reporta `Contract`/`Detected`. |
| **No implementado** | No existe código en el workspace (p. ej. MoQ/QUIC, ICE/DTLS/SRTP). |

Regla de honestidad: nada se reporta `Live` si no abre una sesión real. Los
estados públicos son `Availability::{Live, Detected, Contract, Unavailable}` en
`liucast-encoder`, `CaptureAvailability::{Live, Detected, Contract,
Unavailable}` en `liucast-capture`, `TransportAvailability::{Live, Contract,
Unavailable}` en `liucast-transport`, `ValidationState::{Unverified, Verified,
ProbeFailed}` en `liucast-hw-probe` y `UiModuleState::{Live, Contract,
Unavailable}` en `liucast-ui-core`.

---

## 1. Grafo DAG de nodos y presupuestos de tiempo

El [shell nodal de fase 2](phase2-nodal-editor.md) documenta Studio Lite, el
flujo de autoría vigente y el retiro del prototipo visual. El rediseño
definitivo desde cero, sin estética pixel art ni retro, sigue pendiente;
las referencias a la interfaz retro de esta especificación son históricas.

Consulta [Fase 1: núcleo DAG y frontera OBS](phase1-dag-obs.md) para el ABI de
planificación Blood, los contratos del ejecutor y la auditoría upstream.

### 1.1 Estado real

**El grafo tipado existe como modelo (`crates/graph`, `liucast-graph`)**: define
`PortKind::{Video,Audio,Widget,Control}`, `PortCodec`, payloads fuertemente
tipados (`PortPayload::{VideoFrame(VideoLayout), AudioPcm(PcmLayout),
WidgetOverlay, ControlSignal}`), conversiones explícitas declaradas
(`DECLARED_CONVERSIONS`: `Rgba8<->Bgra8`, `Rgba8/Bgra8->Nv12`,
`S16Le/F32Le->MixBus`, `MixBus->S16Le`, más identidad), `PortFallback::{Silence,
BlackFrame, EmptyOverlay, IgnoreControl}`, `EdgeKind::{Forward,Feedback}`
(ciclos solo declarados y solo por `ControlSignal`), `Subgraph` con frontera de
puertos y parámetros publicados (compound nodes, p. ej. `CANAL 9:16`),
`NodeKind`, `GraphNode`, `GraphEdge`, validación DAG estricta
(`validate`/`topological_order`), plan degradado (`plan`/`plan_with_availability`
con `NodeAvailability::{Live,Contract,Unavailable}` y cascada por
`SourceInactive`, sin invalidar el grafo), resolución de puertos
(`port_statuses`), compilación a **plan de ejecución por rama**
(`compile_with_availability` → `BranchPlan{branches, active_order, inactive,
    solo_nodes}`; cada `Branch` expone `steps`, `active`, `reason` y
`drop_policy: BranchDropPolicy::{NeverDrop, DropOldestResyncKeyframe}`), flags
por nodo `[B]` bypass / `[M]` mute / `[S]` solo
(`set_node_bypass`/`set_node_muted`/`set_node_solo` y sus `toggle_node_*`),
`DegradeReason::{NodeAvailability, SourceInactive, Bypassed, Muted, NotSolo}` con
`label_es()`, un `GraphRunner` con métricas por nodo y por rama (`begin_frame`,
`should_evaluate`, `note_evaluated`, `note_drop`, `metrics() -> GraphMetrics`;
`NodeMetrics` con `evals`, `cache_hits`, `cache_misses`, `last_eval_ns`,
`total_eval_ns`, `max_eval_ns`, `cache_state` y `drop_counters: NodeDropCounters`
con `DropKind::{QueueFull, AwaitingKeyframe, SinkFailed, OutputClosed,
SyntheticBlocked}`; cada `BranchMetrics` refleja `active`, `drop_policy` y
`reason`) y serialización JSON determinista
(`to_json`/`from_json`, `schema_version = 1`, aditiva y compatible con v1 sin
los campos nuevos). Preset `preset_local_mkv_1min`. La UI tiene modo **Nodos**
(`ViewMode::Nodos`) que dibuja nodos, puertos tipados, cables ortogonales,
botones `[B][M][S]` y subgrafos colapsables, y permite arrastrar nodos y
conectar/desconectar puertos (`UiCoreEvent::MoveNode`, `BeginLink`,
`CompleteLink`, `ToggleSubgraph`, `ToggleNodeBypass`/`Mute`/`Solo`). `liucast
record-live` integra el grafo: compila el preset con `--bypass-node`,
`--mute-node` y `--solo-node`, exige la rama 16:9 (nodo 4) y degrada el carril
9:16 (nodo 6) sin detener la grabación local. La ejecución real de las
conversiones de puerto y los kernels de medios siguen viviendo en
`liucast-video`/`liucast-audio` (no en el grafo); los presupuestos de tiempo por
node son todavía el contrato de esta especificación.

El pipeline vivo es un grafo fijo implícito compuesto por:

- captura (`crates/capture`: `VideoCaptureSource`, `AudioCaptureSource`),
- codificación (`crates/encoder`: `EncoderRegistry`, `EncoderSession`),
- multiplexado y salidas (`crates/stream`: `MultiStream`, `OutputConfig`,
  `PacketSink`),
- contenedores (`crates/container`, `crates/mkv`: `Muxer`, `FlvMuxer`,
  `Fmp4Muxer`),
- escenas y fuentes (`crates/core`, `crates/control`: `Scene`, `Source`,
  `StudioController`),
- overlays de widgets (`crates/widget`: `WidgetCanvas`, `WidgetLayout`,
  `EventBus`).

El contrato tipado de puertos de abajo es la especificación del modelo ya
existente en `crates/graph`.

### 1.2 Tipos de puerto

Todos los puertos transportan tipos Rust internos con ownership explícito; nada
pasa por la frontera Blood en forma de frame o buffer (regla 6 de
`docs/blood-rust-boundary.md`). En `liucast-graph` el contrato se modela con
`PortPayload` (layout tipado) y una tabla única de conversiones aceptadas
(`DECLARED_CONVERSIONS`); `connect` y `validate` comparten el mismo gate
(`resolve_conversion`), de modo que cualquier cruce no declarado se rechaza con
`GraphError::IncompatiblePayloads`.

```text
VideoFrame    = RawVideoFrame de liucast-codec                       (IMPLEMENTADO)
                { width, height, format: Rgba8|Bgra8|Nv12|Yuv420p,
                  stride, pts, dts, timebase_num, timebase_den, data }
                payload de grafo: PortPayload::VideoFrame(VideoLayout)
AudioPcm      = RawAudioBuffer de liucast-codec                       (IMPLEMENTADO)
                { sample_rate, channels, format: PcmS16Le|PcmF32Le,
                  pts, timebase_num, timebase_den, data }
                payload de grafo: PortPayload::AudioPcm(PcmLayout::S16Le|F32Le|MixBus)
WidgetOverlay = lista ordenada (z_index) de Widget con WidgetPlacement y
                WidgetConfig aplicados a un CanvasId                 (CONTRATO nuevo)
                payload de grafo: PortPayload::WidgetOverlay
                + WidgetEvent ya normalizado por EventBus           (IMPLEMENTADO en widget)
ControlSignal = comando versionado con schema_version, destino (canvas/salida/
                widget) y accion tipada (iniciar/parar, cambiar codec, bitrate,
                fps, layout, mock on/off)                           (CONTRATO nuevo;
                base existente: UiCoreEvent / UiCoreCommand)
                payload de grafo: PortPayload::ControlSignal
```

Conversiones declaradas en `crates/graph` (cualquier otra combinación mismo
tipo se rechaza de forma determinista):

| Desde | Hasta | `Conversion` | Kernel real |
|---|---|---|---|
| `VideoFrame(Rgba8)` | `VideoFrame(Bgra8)` | `RgbaToBgra` | `liucast-video` (permuta) |
| `VideoFrame(Bgra8)` | `VideoFrame(Rgba8)` | `BgraToRgba` | `liucast-video` (permuta) |
| `VideoFrame(Rgba8)` | `VideoFrame(Nv12)` | `RgbaToNv12` | `liucast-video::rgba_to_nv12` |
| `VideoFrame(Bgra8)` | `VideoFrame(Nv12)` | `BgraToNv12` | `liucast-video::rgba_to_nv12` |
| `AudioPcm(S16Le)` | `AudioPcm(MixBus)` | `Pcm16ToMixBus` | `liucast-audio::AudioMixer` |
| `AudioPcm(F32Le)` | `AudioPcm(MixBus)` | `PcmF32ToMixBus` | `liucast-audio::AudioMixer` |
| `AudioPcm(MixBus)` | `AudioPcm(S16Le)` | `MixBusToPcm16` | `liucast-audio::AudioMixer` |
| mismo layout | mismo layout | `Identity` | copia directa |

Puertos opcionales con respaldo declarado (`PortFallback`): el `AudioMix` acepta
`mic` (requerido) + `system` (opcional, `Silence`); toda salida acepta `widget`
(`EmptyOverlay`) y `control` (`IgnoreControl`); los widgets aceptan `control`
(`IgnoreControl`). Si la fuente de un puerto opcional está inactiva o
ausente, el puerto resuelve a su fallback en lugar de invalidar el nodo
(`Graph::port_statuses`).

Cada arista del grafo declara el código (`VideoCodec`/`AudioCodec`), el formato
de bitstream (`BitstreamFormat`) y la relación de tiempo (`FrameRate`).
`EncodedPacket::validate()` ya impone las invariantes base: timebase no nulo y
`dts <= pts`; `composition_offset()` da el offset PTS−DTS para B-frames.

### 1.3 Nodos (mapeo sobre lo existente)

| Nodo | Crate/tipo real | Estado |
|---|---|---|
| Captura de vídeo Wayland/portal | `capture::linux::WaylandPortalBackend` (`libdbus-1.so.3` + `libpipewire-0.3.so.0`) | **Implementado** (Linux, consentimiento del portal) |
| Captura de vídeo PipeWire directo | `capture::linux::PipeWireBackend`, `LIOCAST_PIPEWIRE_TARGET` / `settings.source` | **Implementado** (requiere nodo explícito) |
| Captura DRM/KMS | `capture::linux::DrmKmsBackend` (ioctls `GETRESOURCES`/`GETCRTC`/`GETFB2`/`PRIME_HANDLE_TO_FD`, mmap) | **Implementado** limitado (fb primario lineal 8-bit, requiere DRM master) |
| Captura de vídeo sintética | `capture::SyntheticVideoSource` | **Implementado** (tests) |
| Captura de audio ALSA | `capture::linux::AlsaBackend` (`libasound.so.2`, S16_LE, 100 ms) | **Implementado** (Linux) |
| Captura V4L2 | `CaptureBackendKind::V4l2` | **Contrato** (solo detección) |
| Captura DXGI Desktop Duplication | `capture::windows::dxgi` (`dxgi.dll`+`d3d11.dll`, staging BGRA/RGBA) | **Implementado** (compilado cross; sin ejecución nativa Windows) |
| Captura WGC | `capture::windows::detected_backend` (`combase.dll`) | **Contrato** (solo detección; item/frame pool sin implementar) |
| Captura WASAPI | `capture::windows::wasapi` (`mmdevapi.dll`+`ole32.dll`, S16_LE, loopback opcional) | **Implementado** (compilado cross; sin ejecución nativa Windows) |
| Mezcla de audio | `capture::AudioMixer` (`push_s16le`, `mix`, `set_volume`, `set_muted`) | **Implementado** escalar; sin resampleo |
| Filtro color/dither/ruido | `crates/video` (`liucast-video`): BT.709/BT.2020 limited/full, Bayer 4x4/8x8, ruido conmutable, blend premultiplicado, crop/scale bilineal/bicúbico, NV12, SIMD AVX2/SSE4.1/NEON con fallback portable bit-exacto, composición determinista 16:9 + 9:16; `ui_core::ChromeState` (`dither_at`, `noise_at`) en renderer UI; `encoder::vaapi::frame_to_nv12` | **Implementado** (CPU/SIMD, bit-exacto); composición GPU/DMA-BUF: **Contrato** |
| Widget cámara/texto/imagen/chat/alerta/donación/métricas | `widget::WidgetKind::{Camera,Text,Image,Chat,Alert,Donation,Metrics}`, `widget::WidgetCanvas`, `snap_rect` | **Implementado** (layout, snap, evento mock); render compuesto sobre el vídeo: **Contrato** |
| Codificación | `encoder::{EncoderRegistry, EncoderSession, SoftwareBackend, VaapiBackend}` | **Implementado**: VA-API H.264 Linux, software RAW/PCM/AAC-LC; resto `Detected`/contrato |
| Salida MKV/FLV/fMP4 | `container::{Muxer, FlvMuxer, Fmp4Muxer}`, `mkv` | **Implementado** |
| Salida local grabación | `app::record_live`, `media::PacketRecorder`, `replay::PacketRingBuffer` | **Implementado** (MKV); replay en memoria |
| Salida Twitch/YouTube | `platform::PlatformKind::{Twitch,YouTube}` + `transport::RtmpSink`/`RtmpsSink` | **Implementado** a nivel de transporte/plan; publish real no validado |
| Chat Twitch | `platform::twitch_chat::{TwitchChatClient, parse_irc_line, chat_from_privmsg, alert_from_usernotice}` | **Implementado** (IRCv3 WSS/TLS 1.3 o IRC crudo 6697; probado con servidores simulados, no contra servidor real) |
| Chat YouTube | `platform::youtube_chat::{YouTubeChatClient, YouTubeChatConfig}` sobre `auth::http::get`/`get_system` | **Implementado** (`liveChatMessages.list`, Bearer, polling/backoff; probado con transporte HTTP simulado, no contra API real) |
| Eventos TikTok | `platform::tiktok_bridge::{TikTokBridgeServer, parse_bridge_payload}` | **Puente local no oficial** (webhook loopback; TikTok sigue `RequiresApproval`/`Contract`) |
| Salida TikTok | `PlatformKind::TikTok`, `ApiAccess::RequiresApproval` | **Contrato** (requiere aprobación) |
| Salida RTMP/RTMPS genérica | `TransportKind::{Rtmp,Rtmps}`, `RtpSink`/`RtmpsSink` | RTMP **Implementado** protocolo; RTMPS **Implementado** Linux (TLS 1.3 real) sin ingest validado |
| Salida SRT | `transport::srt::{SrtContract, SrtPacketizer, SrtHandshake}` | **Contrato** |
| Salida WHIP | `transport::whip::{WhipClient, SdpOffer, SdpAnswer}` | **Contrato** |
| MoQ/QUIC | — | **No implementado** |

### 1.4 Validación del DAG

Reglas que `liucast-graph` verifica antes de compilar un plan (`Graph::validate`):

1. **Aciclicidad:** detección de ciclos por DFS topológico (Kahn) sobre aristas
   `Forward` tipadas; error `GraphError::Cycle` si quedan nodos sin ordenar.
2. **Ciclos declarados (feedback):** solo se aceptan aristas `EdgeKind::Feedback`
   creadas con `Graph::connect_feedback`; deben transportar `ControlSignal`
   (`GraphError::FeedbackNotControl` en otro caso), no cuentan para el orden
   topológico ni para la alcanzabilidad y el motor las retrasa un tick. Un
   ciclo cerrado con aristas `Forward` se rechaza siempre.
3. **Alcanzabilidad:** todo nodo debe ser alcanzable desde una fuente (nodo sin
   entradas requeridas) por aristas `Forward`; error `GraphError::Unreachable`.
4. **Compatibilidad de puertos:** tipo de puerto idéntico, códec compatible y
   conversión de payload declarada (`resolve_conversion`); cualquier cruce no
   declarado produce `GraphError::IncompatiblePayloads`.
5. **Ocupación única:** cada entrada admite una sola arista
   (`GraphError::InputOccupied`) y toda entrada requerida debe estar cableada
   (`GraphError::MissingRequiredInput`).
6. **Fan-out permitido:** 1 fuente → N salidas con lienzos independientes
   (`Canvas{width,height,fps,scale_mode}`), tal como hace hoy `MultiStream`.
7. **Subgrafos colapsables / compound nodes:** nodos agrupados con `subgraph_id`
   estable; un subgrafo puede exponer `inputs`/`outputs` de frontera y
   `params` publicados (p. ej. `CANAL 9:16` con `bitrate_kbps` y `resolucion`),
   editables sin expandir (`Graph::set_subgraph_param`) y persistentes en JSON.
   Cada subgrafo declara su canvas destino (`CanvasId` 1 = 16:9, 2 = 9:16; ver
   `ui_core::CANVAS_LANDSCAPE`, `CANVAS_PORTRAIT`). Colapsar/expandir no cambia
   el orden topológico ni la semántica de tiempos.
8. **Degradación sin invalidar:** `Graph::plan()` (y
   `Graph::plan_with_availability`) deja fuera de `order` los nodos `Contract`/`Unavailable` y los nodos aguas
   abajo con entrada requerida dependiente de un nodo inactivo
   (`DegradeReason::SourceInactive`), reportando el motivo en `inactive`. Los
   puertos opcionales resuelven a su `PortFallback` (`port_statuses`). El grafo
   nunca se invalida por falta de hardware/red.
9. **Compilación por ramas y flags `[B][M][S]`:** `Graph::compile_with_availability`
   produce un `BranchPlan` con una `Branch` por nodo de salida (con `steps`,
   `active`, `reason` y `drop_policy`) y el `active_order` de nodos a evaluar.
   - `[B]` bypass (`set_node_bypass`): el nodo no se evalúa y sus consumidores
     resuelven la entrada al productor aguas arriba con la conversión declarada;
     si no hay productor compatible el consumidor se degrada con
     `DegradeReason::Bypassed(source)`.
   - `[M]` mute (`set_node_muted`): el nodo y sus descendientes por entrada
     requerida quedan inactivos con `DegradeReason::Muted(id)`.
   - `[S]` solo (`set_node_solo`): solo sobrevive el alcance del nodo en solo
     (él y sus ancestros); el resto queda inactivo con `DegradeReason::NotSolo(id)`.
   - El carril 16:9 (nodo 4) de `local-mkv-1min` es obligatorio; el carril 9:16
     (nodo 6, `TIKTOK 9:16` modelado como salida local) es opcional y se omite
     limpiamente si el plan lo deja inactivo.
10. **Runner y métricas por nodo:** `GraphRunner::new(&plan)` crea el estado
    atómico del runner (`begin_frame(seq)`, `should_evaluate(node, seq)`,
    `note_evaluated(node, elapsed_ns)`, `note_drop(output_node, kind)`,
    `metrics() -> GraphMetrics`). `GraphMetrics` expone `compiled_at_seq`,
    `nodes: Vec<NodeMetrics>` y `branches: Vec<BranchMetrics>`; las ramas
    inactivas no se evalúan y refrescan su estado de caché (`CacheState::Empty`,
    `Valid`, `Stale`, `Bypassed`, `Muted`) sin recalcular ramas inactivas.
    `StudioController` mantiene `graph_plan`/`graph_runner` y publica
    `graph_metrics()` en `TelemetrySnapshot.graph`.
11. **Integración en `record-live`:** `--bypass-node N`, `--mute-node N` y
    `--solo-node N` compilan el preset; si la rama 16:9 queda inactiva el
    pipeline falla con un error explícito del grafo. Si la rama 9:16 queda
    inactiva o falla en tiempo de ejecución (sesión VA-API, composición,
    broadcast o validación), se registra `9:16 lane degraded: …` y la grabación
    16:9 continúa hasta el final.
12. **Serialización determinista:** orden estable por `node_id`/`edge_id`
   (mapas ordenados tipo `BTreeMap`, nunca `HashMap` sin orden), versión de
   esquema explícita (`schema_version = 1`), campos aditivos para subgrafos
   compuestos y `EdgeKind` (compatible con JSON v1 antiguo) y round-trip
   determinista (`to_json()` byte a byte estable tras `from_json`). El archivo
   `.lcg` (v2) antepone la cabecera `LIUCAST-GRAPH 2` al JSON canónico y
   `from_lcg()` migra transparentemente el JSON v1 legado sin cabecera (§1.11).

### 1.5 Presupuestos de tiempo por etapa

Objetivo de diseño para 1080p60 (periodo de cuadro = 16.67 ms). No existe hoy
un scheduler de presupuestos; los valores son el **contrato** para el grafo.

| Etapa | Presupuesto objetivo | Medido hoy (10 s host, 2560x1440@30, `record-live`) |
|---|---|---|
| Captura PipeWire callback → copia CPU | ≤ 1 ms | copia CPU por frame (ver `TODO(opt-hw)` en `crates/capture/src/linux/pipewire.rs`) |
| Conversión BGRA→NV12 | ≤ 4 ms (1080p) | 146.78 ms / 30 frames de 2560x1440 = 4.89 ms/frame (AVX2, 1.77×) |
| Codificación VA-API | ≤ 6 ms | incluida en latencia vídeo avg 18.23 ms / p95 21.20 ms |
| Cola de salida + mux MKV | ≤ 1 ms | sink_write p95 0.10 ms / max 2.48 ms |
| Latencia extremo a extremo (captura→sink) | ≤ 1 periodo + jitter | vídeo avg 18.23 / p95 21.20 / max 90.01 ms; audio avg 47.78 / p95 67.37 / max 71.00 ms |

Criterio de degradación si se excede el presupuesto:

1. **Salida local MKV (`TransportKind::File`)** tiene prioridad absoluta; nunca
   se descarta por congestión de red.
2. **Salidas externas con congestión:** si la cola acotada
   (`OutputConfig.queue_capacity`) se llena, `DropOldest` evicta los paquetes
   más viejos y marca la salida para resync por keyframe (§1.7).
3. **Fallo de sink de red:** backoff exponencial
   (`ReconnectPolicy::delay_for`, inicial 100 ms, máx 5 s, 5 intentos) y, si se
   agota, `DropReason::SinkFailed`; la grabación local y las demás salidas
   siguen.
4. **Fallo de widget/bus de eventos:** se pierden eventos de ese suscriptor;
   `EventBus::publish` es no bloqueante y nunca detiene el pipeline de vídeo.
5. **Fallo de captura o encoder:** error limpio propagado (`record_live`
   detiene el pipeline y reporta `pipeline error`), nunca datos corruptos.
6. **RAW/sintético hacia salidas externas:** bloqueado
   (`DropReason::SyntheticBlocked`) salvo `allow_synthetic` de test.

### 1.6 Plan de 1 clic

`preset_local_mkv_1min` define el plan de 1 clic en el grafo tipado: nodos
1 PANTALLA (WaylandPortal), 2 MIC ALSA, 3 COLOR/TRAMA (filtro), 4 GRABAR MKV,
5 TEXTO (widget) y 6 TIKTOK 9:16 (salida 9:16), con las aristas
1→3, 2→4, 2→6, 3→4, 3→6, 5→4(0,1) y 5→4(2,3). `liucast record-live --output
X.mkv --duration-ms 60000` (Linux, portal/PipeWire + ALSA + VA-API H.264 +
AAC-LC o PCM) materializa los carriles 16:9 y, con `--dual-output`, el 9:16. Los
flags `--bypass-node`, `--mute-node` y `--solo-node` aplican `[B][M][S]` sobre
el preset en `record-live`. El scheduler de medios con presupuestos (§1.5) y la
ejecución real de conversiones de puerto fuera del pipeline siguen como
**contrato**; el `BranchPlan` y el `GraphRunner` ya existen y están exportados.

### 1.7 Contrato exacto de `DropOldest` + resync IDR (implementado)

Implementación real en `crates/stream/src/lib.rs`:

- `OutputConfig.drop_policy: DropPolicy::{DropNewest, DropOldest}` y
  `queue_capacity` (no cero).
- `OutputQueue` = `Mutex<QueueState{ commands: VecDeque<WorkerCommand{Packet,
  Reconnect}>, closed }>` + `Condvar` + capacidad acotada. Un hilo worker por
  salida (`liucast-stream-<id>`) consume la cola; `CloseOnDrop` la cierra al
  salir o ante panic.
- **`DropOldest`:** al hacer `push_packet`, mientras `len >= capacity` hace
  `pop_front()` de `WorkerCommand::Packet` (incrementando `evicted_packets`);
  luego encola el nuevo paquete. El productor no se bloquea. `DropNewest`
  rechaza el nuevo paquete cuando está llena.
- **Resync por keyframe:** una evicción activa `needs_keyframe`. El worker, al
  ver `needs_keyframe.swap(false)` sin estar ya en resync, entra en
  `awaiting_keyframe = true` e incrementa `resyncs`. Mientras `awaiting_keyframe`
  es true, **todo paquete que no sea keyframe válido se descarta** con
  `DropReason::AwaitingKeyframe`. Se considera keyframe válido (`is_valid_keyframe`)
  si: `codec.is_video() && keyframe && !data.is_empty() && validate().is_ok()`.
  Al entregar por primera vez un keyframe válido, `awaiting_keyframe` vuelve a
  false y se reanuda.
- **Contadores por motivo:** `DropReason::{QueueFull, AwaitingKeyframe,
  SinkFailed, OutputClosed, SyntheticBlocked}` y `DropCounters` con esos campos
  y `total()`, expuestos en `OutputStats{connected, queued, packets_sent,
  bytes_sent, packets_dropped, drop_reasons, awaiting_keyframe, resyncs,
  reconnects, bitrate_bps, last_error}`.
- **Reconexión:** `PacketSink` (`send`→`SinkError{message, retryable}`,
  `reconnect`→`Result<(), SinkError>`). Un error retryable en el worker duerme
  `ReconnectPolicy::delay_for(attempt)` y llama a `reconnect()`; `delay_for`
  duplica desde `initial_delay` hasta `max_delay` (100 ms→5 s, 5 intentos por
  defecto); al agotarse registra `DropReason::SinkFailed`.
- **Pruebas reales:** `stream::tests::drop_oldest_evicts_old_frames_and_resumes_only_at_keyframe`,
  `drop_oldest_delivers_every_frame_without_congestion`, y la integración
  `crates/app/tests/reconnect_mkv.rs::destination_drop_reconnects_with_backoff_while_other_outputs_and_mkv_stay_active`
  (salida 16:9 + 9:16 caída + MKV local, `DropOldest`, backoff creciente,
  resync por keyframe y MKV válido).

### 1.8 Multistreaming y doble lienzo (implementado)

- `stream::Canvas{width,height,fps,scale_mode}` con `landscape_1080p60()` y
  `portrait_1080x1920_60()`; `ScaleMode::{Fill, Fit, Stretch}`.
- `stream::scale_rgba(frame, target_w, target_h, mode)` es la referencia (RGBA/BGRA,
  escalar; `TODO(opt-hw)` para SIMD/GPU).
- `MultiStream::start(outputs) -> MultiStream`, `broadcast(&packet) ->
  Vec<OutputSendResult>`, `stats()`, `output_stats(id)`, `reconnect(id)`,
  `stop()`.
- `ui_core::OutputFormat::{Landscape, Portrait}` = 16:9 1920x1080@60 y 9:16
  1080x1920@30 para el borrador de salida de la UI.
- `hw_probe::OutputProfile::twitch_youtube_1080p60()` (H.264/AAC 6000/160k,
  CBR, IDR 120) y `tiktok_vertical_1080x1920_30()` (4500/128k, IDR 60).

### 1.9 Contenedores tolerantes a cortes (implementado)

- **MKV (`crates/mkv`):** salida en streaming sin *seek*.
  - El Segment se escribe con tamaño desconocido (`0x18538067` + vint
    `01 ff ff ff ff ff ff ff`) y el `Info` omite `Duration (0x4489)`; nada se
    parchea al finalizar.
  - `MkvMuxer::write_frame_with_duration` escribe **un cluster por bloque** e
    inmediatamente llama a `writer.write_all`; `bytes_written` se actualiza por
    bloque. `MkvMuxer::flush()` fuerza el `flush` del escritor y
    `MkvMuxer::duration_ms()` deriva la duración de las duraciones de bloque.
  - `parse_mkv` tolera truncamiento: si el Segment es desconocido o excede lo
    disponible parsea lo presente; los bloques incompletos se saltan y los
    elementos truncados detienen la lectura sin error, devolviendo todas las
    pistas y bloques completos anteriores al corte.
- **fMP4 (`crates/container/src/fmp4.rs`):** fragmentación alineada a keyframes.
  - `Fmp4Muxer::new` escribe `ftyp` + `moov` (`mvex/trex`) y hace `flush`.
  - `write_packet` bufferiza muestras por pista en `pending`; cuando llega un
    keyframe de vídeo con muestras pendientes llama a `flush_fragment()`.
  - `flush_fragment()` (público) escribe un `moof` (`mfhd`, por pista `traf`
    con `tfhd` flags `0x020000` default-base-is-moof, `tfdt` v1 y `trun` con
    data-offset/duración/tamaño/flags y versión 1 solo si hay
    `composition_offset`), un `mdat` contiguo y llama a `writer.flush()`; cada
    fragmento es autocontenido tras el init segment. `finish()` vacía el último
    fragmento y hace `flush`.
  - `parse_fmp4` devuelve `Fmp4Summary { has_ftyp, has_moov, truncated,
    fragments: Vec<Fmp4FragmentInfo> }` con `Fmp4FragmentInfo { sequence_number,
    moof_offset, mdat_payload_len, samples: Vec<Fmp4SampleInfo> }`; valida
    `mdat == sum(sizes)`, tolera cajas de 64 bits y marca `truncated` en lugar
    de fallar ante un `moof`/`mdat` incompleto.
  - **Verificación:** `ffprobe_tolerance.rs` (integración; se salta sin
    `ffprobe`) valida archivos MKV y fMP4 completos y truncados (corte en
    frontera de fragmento y corte abrupto) detectando H.264+AAC con `ffprobe`;
    los tests unitarios cubren alineación de keyframes (`fragments_align_to_video_keyframes`)
    y truncamiento en cada 11 bytes (`truncated_fmp4_keeps_only_complete_fragments`).
- **Límites honestos:** MKV no escribe `Duration`, `Cues` ni `SeekHead`; fMP4
  no emite `sidx`/`mfra` (no hay índice para HLS/DASH todavía) y no soporta
  `moof`/`mdat` con datos intercalados fuera de orden.

### 1.10 Interacción del grafo e inspector contextual (implementado)

Modelo en `crates/ui-core/src/lib.rs`, eventos en `crates/ui/src/lib.rs`,
translación de puntero/teclado en `crates/ui/src/native/interaction.rs` y dibujo
en `crates/ui/src/native/{mod,x11,win32}.rs`. El grafo conserva su estado
(selección, preset, cámara) al cambiar entre pestaña `RAPIDO` y `NODOS`.

**Selección múltiple y marquee (caja de recorte).**
- `Ctrl+clic` o `Shift+clic` sobre un nodo emite `UiEvent::ToggleNodeSelection`
  (`HitMap` consulta el estado con modificadores X11 `ShiftMask/ControlMask/Mod1Mask`
  y Win32 `GetKeyState`). El foco del inspector muestra solo el último nodo
  alternado.
- Arrastrar desde el fondo vacío del canvas emite `CancelLink` (si había un
  cable pendiente) + `BeginMarquee{x,y}`; durante el arrastre `UpdateMarquee` y
  al soltar `EndMarquee`. El rectángulo se dibuja como borde punteado `LIGHT`
  sin región de hit (nunca come clics). Al soltar, el núcleo selecciona todos
  los nodos visibles cuyo cuadro intersecta la caja; una caja menor de 4 px
  limpia la selección. Los subgrafos colapsados no aportan nodos.
- Arrastrar cualquier nodo de una selección múltiple emite `MoveNodes` con las
  posiciones de todos los seleccionados desplazadas por el mismo delta (clamp
  a `0..GRAPH_MAX_X/Y`); el clic sin arrastrar dentro de la selección no la
  reinicia.
- `Supr` elimina todos los nodos seleccionados (`DeleteSelectedNodes`, con
  sus cables y parámetros); los nodos del preset se pueden quitar.

**Desconexión rápida y snap.**
- `Alt+clic` sobre un nodo quita todos sus cables (`DisconnectNode`); sobre
  puertos `Alt+clic` o `Shift+clic` emite `DisconnectPort{node,port,out}` (un
  puerto de salida o la entrada). Sin modificadores el clic sigue siendo
  `BeginLink`/`CompleteLink`.
- Botón `SNAP NO/SI` en la esquina superior derecha del canvas
  (`GRAPH_SNAP_BUTTON`) emite `ToggleSnapGrid`; con snap activo las posiciones
  se redondean a rejilla de 24 px (`GRAPH_GRID`).

**Paleta y búsqueda por categoría.**
- Cabecera del grafo: botones `ENTRADA`, `FILTRO`, `WIDGET`, `SALIDA`
  (`PaletteCategory`) y campo `BUSCAR NODO`. Clic en categoría emite
  `SetPaletteCategory` (abre la paleta); clic en el campo emite `TogglePalette`.
  Con la paleta abierta, las letras y `Backspace` van al término de búsqueda
  (`PaletteChar`/`PaletteBackspace`) y `Esc` la cierra.
- Lista superpuesta de resultados (máx. 8 filas) sobre el canvas; cada fila
  muestra `etiqueta_es type_name` y clic emite `PaletteAdd(NodeKind)`, que
  inserta el nodo en el siguiente hueco libre, lo selecciona y revalida el DAG.
  El filtrado es insensible a mayúsculas sobre etiqueta, `name()` y
  `type_name()`.

**Miniaturas bitmap por nodo.**
- Cada nodo pinta un mapa de bits 12x10 representativo de su tipo en la
esquina superior derecha (`draw_node_thumbnail`): barras verdes para audio,
marco de cámara/imagen, tablero de dithering, líneas de chat, glifo `T`,
icono de alerta/donación, barras de métricas y bloque de salida coloreado por
`NodeAvailability::{Live,Contract,Unavailable}`. No solapa el puerto de salida
ni el título (recortado en `nx+80`).

**Inspector contextual (panel derecho en modo Nodos).**
- Con un nodo seleccionado, el panel derecho sustituye las tarjetas de módulos
  por `INSPECTOR`: título y nodo, tipo + disponibilidad, `ESTADO:` honesto
  para salidas (`LOCAL`, `EN VIVO`, `CONTRATO`, `NO DISP.`) y **solo** los
  controles de la clase del nodo (`inspector_controls`):
  - `CAMARA` → `CROP -/+` y `ESC -/+` (`NodeCropDelta`/`NodeScaleDelta`).
  - `MIC ALSA`/`MEZCLADOR` → `GAN -/+` (`NodeGainDelta`) y `MUTE`
    (`ToggleNodeParamMute`).
  - `CHAT`/`ALERTA`/`DONAC`/`METRIC`/`IMAGEN` → `MOCK SI/NO` (`ToggleNodeMock`).
  - `TEXTO` → `MOCK` + campo `TEXTO:` (`ToggleNodeTextFocus` + `InspectorChar`
    / `InspectorBackspace`).
  - `SALIDA` → campo `DESTINO:` editable (`ToggleNodeIngestFocus` +
    `InspectorChar`/`InspectorBackspace`) con el valor por defecto del tipo.
  - Captura sin audio y filtro `COLOR/TRAMA` → sin controles.
- El campo de texto enfocado se marca con un borde `LIGHT` a 1 px fuera del
  recuadro; `Esc` lo desenfoca (`BlurInspector`) y devuelve el teclado a los
  atajos globales. `InspectorChar` solo edita `text` (texto) o `ingest`
  (salida) según el tipo del nodo seleccionado.

**Atajos de teclado (modo Nodos, sin campo enfocado).**

| Entrada | Acción |
|---|---|
| `Ctrl+clic` / `Shift+clic` nodo | Añadir/quitar de la selección múltiple |
| `Alt+clic` nodo | Desconectar todos sus cables |
| `Alt/Shift+clic` puerto | Desconectar ese puerto |
| Arrastrar sobre lienzo vacío | Caja de selección (marquee) |
| `Supr` | Borrar nodos seleccionados |
| `Tab` / `F6` | Alternar `RAPIDO` ↔ `NODOS` |
| `Esc` | Cancelar paleta/campo, si no salir |
| `F1`–`F5` | Guardar layout, `TRAMA`, `RUIDO`, `MOCK`, `GRABAR` |
| `1` / `2` | Lienzo 16:9 / 9:16 |

**Pruebas:** `ui-core` (`multi_selection_and_marquee_select_intersecting_nodes`,
`palette_filters_by_category_and_query_and_adds_nodes_selected`,
`inspector_exposes_only_relevant_controls_and_edits_params`,
`view_mode_switch_preserves_graph_selection_and_preset` y afines),
`ui` (`modifier_clicks_toggle_selection_disconnect_and_ports`,
`empty_canvas_drag_emits_marquee_begin_update_and_end`,
`multi_selection_drag_moves_every_selected_node_by_the_same_delta`,
`palette_category_search_snap_and_add_are_hittable`,
`inspector_controls_and_keyboard_focus_map_to_events`,
`graph_palette_category_search_overlay_and_snap_are_hittable`,
`graph_marquee_selection_renders_high_contrast_outlines`,
`graph_nodes_paint_bitmap_thumbnails`,
`inspector_shows_only_relevant_controls_for_the_selected_node`,
`inspector_focus_draws_light_outline_around_the_edit_field`).

### 1.11 Hot-swap atómico, `.lcg` y presets (implementado)

**Presets (`crates/graph/src/lib.rs`).** `PRESETS = ["16:9-twitch",
"dual-16x9-9x16", "local-mkv-1min"]` y `Graph::preset(name) -> Result<Graph,
GraphError>` (valida antes de devolver; nombre desconocido →
`GraphError::UnknownPreset`):

| Preset | Nodos | Salidas | Uso |
|---|---|---|---|
| `local-mkv-1min` | 6 (ids 4 y 6) | MKV 16:9 (nodo 4) + TikTok 9:16 (nodo 6, `Contract` real) | Grabación de 1 clic |
| `16:9-twitch` | 5 (id 4) | Twitch 16:9 (nodo 4) + widget CHAT (nodo 5) | Emitir a Twitch |
| `dual-16x9-9x16` | 6 (ids 4 y 6) | Twitch 16:9 (nodo 4) + TikTok 9:16 (nodo 6) | Multistream 16:9/9:16 |

**Archivo `.lcg` (v2).** `Graph::to_lcg()` = `LIUCAST-GRAPH 2\n` + JSON
canónico (`to_json`, sigue siendo `schema_version = 1`, ordenado por id) +
`\n`; byte a byte determinista e independiente del orden de inserción de nodos y
cables. `Graph::from_lcg(text)`: cabecera `LIUCAST-GRAPH <N>` → `N != 2`
`GraphError::SchemaVersion(N)`, cabecera inválida → `GraphError::Json`; sin
cabecera → `from_json` (JSON v1 legado, migración transparente). Siempre valida
con `validate()` (un grafo estructuralmente inválido se serializa pero no se
carga).

**Runner con herencia (`GraphRunner::new_carrying`).** Construye el runner del
plan nuevo copiando del anterior los contadores atómicos del mismo `node_id`
(`evals`, `cache_hits`, `cache_misses`, `last_seq`, tiempos de evaluación y
`drop_counters`) y el número de `seq`; los ids nuevos empiezan a 0. El swap no
reinicia métricas de la rama de grabación ni el reloj de frames.
`// TODO(opt-hw):` el swap copia slots a un `Vec` nuevo; el motor en vivo debe
reutilizar el almacenamiento en sitio o publicar el plan con RCU/ArcSwap.

**Hot-swap atómico (`crates/control/src/lib.rs`).**
`StudioController::hot_swap_graph(graph)` compila el candidato
(`execution_plan`) **antes** de mutar: si falla, grafo, plan y runner previos
quedan intactos (rollback). Si compila, publica grafo + plan + runner carrying
sin tocar `active`, el encoder, `frame_seq` ni `last_output_drops`: la
grabación activa no se detiene. `set_graph`, `recompile_graph` y
`toggle_node_{bypass,mute,solo}` pasan por el mismo camino (los toggles mutan
una copia candidata). `apply_graph_edit(|g| ...)` aplica una edición suelta con
el mismo rollback. `// TODO(opt-hw):` publicar con RCU/ArcSwap sin lock de
escritor ni clonar el plan.

**CLI y UI.** `liucast graph list-presets`, `liucast graph preset NAME
--output PATH.lcg`, `liucast graph validate PATH`, `liucast graph migrate IN
[--output OUT]` (`crates/app/src/main.rs`). `liucast record-live --graph
PATH.lcg` carga un grafo guardado (debe conservar los nodos de salida 4 y 6; los
flags `--bypass-node/--mute-node/--solo-node` se aplican encima).
`UiCoreEvent::ApplyGraphPresetByName(String)` y
`UiCoreSnapshot.graph_presets` (`crates/ui-core`); nombre desconocido →
`status = "preset rechazado: …"` sin alterar el grafo.

**Pruebas de caos.** `graph`: `presets_validate_and_compile_with_expected_lanes`,
`lcg_round_trip_is_deterministic_and_migrates_legacy_json`,
`graph_runner_new_carrying_preserves_metrics_by_node_id_and_sequence`.
`control`: `hot_swap_graph_is_atomic_and_keeps_streaming_and_metrics`,
`hot_swap_rejects_cycles_without_touching_state`,
`resolution_change_and_sink_failure_keep_the_other_lane_recording`. `ui-core`:
`apply_graph_preset_by_name_switches_presets_and_rejects_unknown_names`. `app`:
`graph_commands_list_write_validate_and_migrate_lcg`,
`graph_option_loads_lcg_preset_for_the_gate` (en `record_live.rs`).

---

## 2. Sincronización A/V, color/dithering y backpressure

### 2.1 Reloj y timeline (implementado en `record-live`)

- **Reloj:** `std::time::Instant` monotónico. `origin: Instant` común a todos
  los hilos.
- **Timebase de timeline:** `TIMELINE_TIMEBASE = 1/1_000_000_000` (nanosegundos)
  usado por pistas de vídeo y audio para que ambos compartan reloj.
- **Vídeo:** `pts_ns = capture_instant.saturating_duration_since(origin)` donde
  `capture_instant = source.last_frame_instant()` (instante del callback de
  captura PipeWire). `frame.pts = frame.dts = pts_ns`.
- **Submuestreo a fps pedido:** el portal puede entregar a la frecuencia del
  monitor (60/144 Hz). Con `period_ns = 1e9 / fps` y `early_margin =
  period_ns / 8`: se salta el frame si `pts_ns + early_margin < due`
  (contando `capture_skipped`); el siguiente `due` avanza en múltiplos de
  `period_ns` hasta superar `pts_ns + period_ns/2`. El PTS sigue siendo tiempo
  real de pared.
- **Audio:** `anchor_instant` = `last_buffer_start_instant()` del primer buffer;
  el offset de muestras `buffer_pts_samples * 1e9 / sample_rate` se suma a
  `anchor` y se resta `origin` para obtener `pts_ns`. El mezclador
  (`AudioMixer`) asigna `pts` en muestras y `record_live` lo convierte a ns.
- **Anomalías:** si el delta de PTS consecutivo es `<= 0` o `> 1 s` se registra
  `warn` con `video PTS anomaly` / `audio PTS anomaly` en `liucast-log`.
- **Validación de pistas:** el MKV se parsea (`parse_mkv`) y timestamps deben
  ser monótonos por pista; `av_first_offset_ms` mide el primer desfase (medido
  −6 ms en host).

### 2.2 Deriva A/V (límite real y diseño)

- **No existe** compensación de deriva, PLL de reloj ni resampleo de audio. El
  audio se ancla al primer buffer y se supone velocidad constante del reloj del
  dispositivo; ALSA usa `soft_resample=1` y latencia de 100 ms configurada.
- **No se ha medido** una hora a 1080p60 ni deriva A/V larga; el criterio de
  éxito (1 h, <0.1 % drops, sin desincronizar) **sigue pendiente**.
- **Diseño objetivo (contrato):**
  1. Reloj maestro = reloj monotónico de captura de vídeo; el audio se corrige
     contra él por instante de captura (`last_buffer_start_instant`).
  2. Cola jitter de audio + detección de drift por ventana deslizante
     (muestras esperadas vs. transcurridas); si el drift supera ±1 ms/30 s se
     aplica resampleo fraccional o salto de muestras suave.
  3. Pacing de vídeo con `next_due_ns` y tolerancia de jitter; nunca reestampado
     hacia atrás.
  4. Compensación de latencia hardware de entrada ALSA (100 ms) si se exige
     sincronía labial.

### 2.3 Color, dithering y composición de vídeo (implementado)

- **Crate `crates/video` (`liucast-video`):** nodo de vídeo puro en Rust con
  aritmética entera fija; el mismo resultado en todas las arquitecturas.
  - `color`: coeficientes Q16 de BT.709/BT.2020 en rango limitado y completo,
    `rgb_to_yuv`/`yuv_to_rgb`/`rgb_to_luma`.
  - `dither`: matrices Bayer 4x4/8x8 canónicas, offsets Q16 centrados y ruido
    sutil determinista con interruptor `NoiseConfig.enabled` (`PixelEffects`).
  - `nv12`: empaquetado NV12 4:2:0 (luma + croma intercalado) con los mismos
    coeficientes y efectos; conversión `rgba_to_nv12` con dispatch runtime.
  - `blend`: alpha premultiplicado con `div255` exacto; `blend_layer_into`
    recorta capas al lienzo y acepta offsets negativos.
  - `scale`: `plan_scale` (`Fill`/`Fit`/`Stretch`), escalado nearest, bilineal
    (Q8) y bicúbico Catmull-Rom (Q12, tabla de 256 fases) con crop central.
  - `composite`: `Compositor` reutilizable (`compose_rgba`/`compose_nv12`),
    `CompositeConfig` (16:9 1920x1080 y 9:16 1080x1920 por defecto), `Overlay`,
    `compose_dual` (ambos lienzos desde la misma fuente, determinista bit a bit).
  - **SIMD:** AVX2/SSSE3/SSE4.1 en x86_64 (blend 4/2 px por iteración, NV12
    luma+croma vectorial) y NEON en aarch64 (`vld4`, `vpaddlq`, `vmull`),
    seleccionados por detección runtime y con fallback portable bit-exacto.
    Tests de equivalencia bit a bit en `simd/x86.rs`, `simd/neon.rs`,
    `blend.rs` y `nv12.rs`.
  - **Verificación:** `liucast video-smoke` compone 16:9 + 9:16 desde una
    fuente sintética con overlay, imprime backend, layouts y checksums FNV-1a
    y comprueba determinismo (dos pasadas idénticas).
  - `crates/stream::scale_rgba` delega en `liucast_video::scale_frame`.
- **Conversión a NV12 (VA-API):** `encoder::vaapi::frame_to_nv12` acepta
  `PixelFormat::{Rgba8, Bgra8, Nv12, Yuv420p}`. Para RGBA/BGRA produce NV12
  4:2:0 con luma BT.709 studio range: `Y = ((47*R + 157*G + 16*B + 128) >> 8) +
  16` con clamp 16..235; croma U/V a partir de la suma de 2x2 píxeles
  (`rgb_to_u_sum`/`rgb_to_v_sum`). Primaries/transfer/matrix BT.709 declarados
  en la secuencia del encoder.
- **Kernels:** AVX2/SSSE3/SSE4.1 en x86_64, NEON en aarch64 y fallback escalar
  `rgba_to_nv12_portable`; tests bit a bit en `crates/encoder/src/vaapi.rs`.
  Medido 425.49→753.45 Mpixel/s (1.77×) en 2560x1440.
- **Dithering/ruido de la UI (estética 1985–1998):** `ui_core::ChromeState`
  `{dither_enabled, noise_enabled, noise_seed: 0x4c49_5543}`:
  - `dither_at(x,y) = dither_enabled && x&1==0 && y&1==0` (paridad de pares).
  - `noise_at(x,y)` = hash entero `(x*0x9e37_79b1 ^ rotl(y,13) ^ seed)` con
    dos mezclas `>>16`/`>>15` y `&31 == 0` (≈1/32 de los píxeles).
  - El renderer `crates/ui/src/native/mod.rs` aplica el patrón sobre caras
    planas (`x,y` cada 4 px) y los toggles F2 (TRAMA) / F3 (RUIDO) son
    independientes.

### 2.4 Backpressure (implementado y objetivo)

- **Implementado:** cola acotada por salida (`Mutex+Condvar`, ver §1.7),
  `DropOldest` no bloqueante, backoff de reconexión, métricas `OutputStats`, y
  `CloseOnDrop` para evitar colas huérfanas. `EventBus::publish` tiene
  capacidad por suscriptor y descarta cuando el suscriptor va lento
  (`subscriber_dropped`).
- **Problema abierto:** `MultiStream::broadcast` clona el paquete por salida
  (`TODO(opt-hw)` en `crates/stream/src/lib.rs`); con 2+ salidas de alto bitrate
  esto duplica memoria.
- **Diseño objetivo (contrato):** payloads compartidos con `Arc<[u8]>` o
  `EncodedPacket` clone-zero via `Arc`; colas SPSC/ring lock-free por salida;
  pressión de memoria agregada con presupuesto global y degradación de
  bitrate/fps por salida (no global).

---

## 3. Frontera de carga dinámica y FFI Blood↔Rust

### 3.1 Carga dinámica en Linux (implementado)

Todas las bibliotecas externas se cargan con `dlopen`/`dlsym` en módulos
aislados; si faltan símbolos o el dispositivo no existe, el backend se reporta
`Detected`/`Unavailable` o devuelve error limpio. Nunca se simula una sesión.

| Biblioteca | Símbolos comprobados / usados | Consumidor | Estado |
|---|---|---|---|
| `libva.so.2`, `libva-drm.so.2` | `vaInitialize`, `vaQueryConfigProfiles`, `vaCreateSurfaces`, `vaCreateContext`, `vaBeginPicture`, `vaEndPicture`, `vaGetDisplayDRM`, … | `crates/encoder/src/vaapi.rs` | **Implementado** H.264 Linux x64/ARM64 |
| `libpipewire-0.3.so.0` | `pw_init`, `pw_stream_new_simple`, `pw_context_connect_fd`, `pw_stream_dequeue_buffer` | `crates/capture/src/linux/pipewire.rs` | **Implementado** |
| `libdbus-1.so.3` | `dbus_bus_get_private`, `dbus_connection_send_with_reply_and_block`, `dbus_bus_add_match` | `crates/capture/src/linux/dbus.rs` | **Implementado** (portal ScreenCast) |
| `libasound.so.2` | `snd_pcm_open`, `snd_pcm_set_params`, `snd_pcm_readi`, `snd_pcm_recover`, `snd_strerror` | `crates/capture/src/linux/alsa.rs` | **Implementado** (S16_LE, 100 ms) |
| DRM ioctls | `GETRESOURCES`, `GETCRTC`, `GETFB2`, `PRIME_HANDLE_TO_FD` + mmap | `crates/capture/src/linux/drm.rs` | **Implementado** (fb lineal 8-bit, requiere DRM master) |
| `libX11.so.6` | `XOpenDisplay`, `XCreateSimpleWindow`, `XLookupKeysym`, … | `crates/ui/src/native/x11.rs` | **Implementado** (X11/XWayland; Wayland nativo no) |
| `libvulkan.so.1` (`vkCreateInstance`) | detección | `crates/encoder/src/native.rs` | **Detectado** (sesión no implementada) |
| `libnvidia-encode.so.1` (`NvEncodeAPICreateInstance`) | detección | `crates/encoder/src/native.rs` | **Detectado** |
| `libamfrt64.so` (`AMFInit`) | detección | `crates/encoder/src/native.rs` | **Detectado** |
| `libmfx.so.1` (`MFXInit`) | detección | `crates/encoder/src/native.rs` | **Detectado** |
| `/dev/video*` (V4L2 M2M) | detección por dispositivo | `crates/encoder/src/native.rs`, `crates/capture` | **Detectado/Contrato** |
| sesión D-Bus, Wayland, PipeWire socket, `/dev/snd`, `/dev/dri/card*` | detección por env/fs | `crates/capture/src/linux/mod.rs` | **Implementado** |

### 3.2 Equivalentes Windows (compilado en la matriz; sin ejecución nativa)

| DLL / API | Uso | Estado |
|---|---|---|
| `kernel32` (`LoadLibraryW`, `GetProcAddress`, `FreeLibrary`) | detección de backends y loader de Blood | **Implementado** (compilado) |
| `mfplat.dll` (`MFStartup`), `dxgi.dll` (`CreateDXGIFactory1`), `nvEncodeAPI64.dll` (`NvEncodeAPICreateInstance`), `amfrt64.dll` (`AMFInit`), `libmfx-gen.dll`/`libmfxhw64.dll`/`libmfx.dll` (`MFXInit`) | detección de encoders | **Detectado/Contrato** (sin sesión) |
| `dxgi.dll` + `d3d11.dll` | captura DXGI Desktop Duplication (`capture::windows::dxgi`) | **Implementado** (compilado cross; no ejecutado en Windows) |
| `mmdevapi.dll` + `ole32.dll` | captura WASAPI (`capture::windows::wasapi`) | **Implementado** (compilado cross; no ejecutado en Windows) |
| `combase.dll` (WGC) | detección | **Contrato** (item/frame pool sin implementar) |
| `user32`, `gdi32`, `kernel32` | ventana UI Win32 mínima | **Implementado** (compilado; no ejecutado) |
| `advapi32` (`CredReadW`/`CredWriteW`, `repr(C)`) | llavero Windows | **Implementado** (no ejecutado) |
| `shell32`, `ole32` | rutas/host del sistema | **Implementado** (compilado) |
| TLS | raíces `crypt32` ROOT store (`tls::trust`) | **Implementado** (compilado cross; no ejecutado en Windows) |

Regla de futuros backends: si el runtime/driver no está presente en el build,
el backend se compila condicionalmente con `cfg(target_os/target_arch)` y se
reporta `Detected`/`Unavailable`; **nunca** se marca `Live` sin sesión real.
Los handles `dlopen` se abren/cierran por comprobación (no se cachean) —
oportunidad de optimización futura.

### 3.3 Contratos FFI Blood↔Rust (implementado y verificado)

Reglas de `docs/blood-rust-boundary.md` (obligatorias):

1. Ningún tipo de Rust o Blood atraviesa la frontera directamente.
2. Slices como `(puntero, longitud)` con propietario explícito; puntero nulo
   solo válido con longitud cero.
3. Parámetros mutables exclusivos durante toda la llamada; los inmutables no
   se modifican mediante callbacks, globales ni otros hilos.
4. Cada llamada comprueba el registro de trap del hilo antes de aceptar el
   resultado.
5. Los hilos que llaman a Blood se registran con `blood_thread_enter` y se dan
   de baja con `blood_thread_leave`.
6. No se envían secretos, tokens, frames de vídeo ni buffers de audio.
7. Comandos y eventos de negocio llevan versión de ABI y de esquema.
8. Blood no se ejecuta en hilos de captura, codificación, audio ni red.

Símbolos y ABI actuales:

- Rust→Blood: `liucast_blood_probe(input_ptr, input_len, output_ptr,
  output_len) -> i32` (sonda que devuelve el payload invertido); en Windows la
  variante sin callback es `liucast_blood_probe_pure`.
- Blood→Rust: `liucast_host_emit(data_ptr, data_len)` callback con estado
  thread-local (`CALLBACK_STATE`, `take_callback_snapshot()`).
- Hilos/traps: `blood_thread_enter() -> i32`, `blood_thread_leave()`,
  `blood_last_trap_code() -> i32`, `blood_last_trap_msg() -> *const c_char`.
- Runtime Rust: `BloodRuntime::{load_from_path, load_default, probe,
  probe_with_capacity}`, `global_runtime`, `roundtrip`,
  `roundtrip_with_capacity`.
- Empaquetado: Linux `staticlib` (gnu/musl) enlazada; Windows `cdylib` cargada
  con `LoadLibraryW`/`GetProcAddress`. La DLL de Windows se compila desde
  `blood/probe-win` (export `liucast_blood_probe_pure`, sin `liucast_host_emit`)
  con `LIB` o el caché de cargo-xwin y se copia junto al `.exe`; la carga busca
  `LIOCAST_BLOOD_LIBRARY` (runtime), luego la DLL hermana y la ruta compilada.
  Flag único `LIOCAST_BLOOD_SKIP_BUILD` (`1/true/yes/on`, otros valores fallan
  el build); `xtask matrix` lo activa en cross-target y `xtask package` en los
  `.exe`.
- Paquetes: `blood/probe` (Linux, toolchain 0.0.23, compiler `#304e45c1`,
  toolchain sha256 `22bc7b48…`), `blood/probe-win` (Windows cdylib sin
  callbacks) y `blood/core` (reglas puras de layout con tests, sin ABI de
  negocio aún).
- Evolución ABI de negocio prevista (contrato): `abi_version`, `create`,
  `destroy`, `dispatch(command)`, `poll_events`, `snapshot`, con casos dorados
  compartidos Blood/Rust y misma salida antes de sustituir una implementación
  por la otra.
- Overhead: `TODO(opt-hw)` en `crates/blood/src/lib.rs` (batching de llamadas
  pequeñas de alta frecuencia).

---

## 4. Matriz de protocolos y módulos de plataforma

### 4.1 Protocolos de transporte

Fuente real: `transport::protocol_statuses()` y `crates/transport/src/{lib,srt,whip}.rs`.

| Protocolo | Estado | Módulo | Implementado | Falta para `Live` real |
|---|---|---|---|---|
| **RTMP** | `Live` (protocolo; detalle: *"not validated against a real ingest"*) | `crates/rtmp` (`url.rs`, `amf.rs`, `chunk.rs`, `client.rs`) + `transport::{RtmpSink, send_rtmp_packet}` + `container::FlvMuxer` | Handshake, connect/publish, chunk size 4096, AMF0, FLV H.264/AAC, sink TCP con reconnect | Publish real contra ingest con clave real |
| **RTMPS** | `Live` en Linux / `Unavailable` en otros | `net::SystemTls` (TLS 1.3 fail-closed), `rtmp::RtmpClient::connect_tls`, `transport::RtmpsSink` | TLS 1.3, X25519, AES-128-GCM-SHA256, SHA-256/HMAC/HKDF, X.509 v3, raíces Linux, SAN/EKU/fechas, firmas P-256/RSA-SHA256; handshake real `id.twitch.tv:443` y `oauth2.googleapis.com:443` | Publish real con credenciales; raíces/algoritmos extra (TLS 1.2, HRR, PSK, 0-RTT, OCSP/CRL, IDNA); SIMD ya aplicado en AES-GCM/SHA-256 |
| **SRT** | `Contract` | `transport::srt` (`SrtDataPacket`, `SrtControlPacket`, `SrtHandshake`, `SrtMode::{Caller,Listener,Rendezvous}`, `SrtConfig{mode,host,port,stream_id,passphrase,latency_ms}`, `SrtSessionState`, `SrtContract::connect` → `ContractOnly`, `SrtPacketizer`) | Codecs de paquetes de datos/control, handshake, packetizador | Sesiones caller/listener, ACK/NAK, pérdida, TSBPD, cifrado AES |
| **WHIP** | `Contract` | `transport::whip` (`WhipConfig`, `SdpOffer`, `SdpAnswer`, `WhipSession`, `WhipClient::{publish, delete}`) | Señalización HTTP/SDP offer/answer y Location; HTTPS no (TLS en sink WHIP) | ICE, DTLS, SRTP, pacing y medios; TLS para endpoint |
| **MoQ/QUIC** | **No implementado** | — | — | Módulo QUIC (TLS 1.3 sobre UDP, QUIC transport frames) y MoQtransport; solo Rust puro |

Nota clave: el handshake TLS de RTMPS es real (no un stub), pero **ningún
publish RTMP/RTMPS** se ha validado contra un ingest real. El test de
reconexión usa sinks falsos.

### 4.2 `liucast preflight` (fail-closed, implementado)

`crates/app/src/preflight.rs` valida y falla si algún check da error:

- `output`: dimensiones pares en 16..=8192, fps 1..=120, vídeo 100..=100000
  kbps, audio 8000..=1000000 bps, IDR 1..=10 s de duración; H.264/AAC
  (valida el plan de plataforma).
- `credentials`: credencial de plataforma en `SystemSecretStore`
  (`org.liucast.LiuCast`, valor nunca impreso; `liucast_log::secret_presence`).
- `platform`: `PlatformRegistry` valida clave/ingest/URL (RTMPS exige
  `rtmps://`, RTMP rechaza `rtmps://`; TikTok añade `required_actions`).
- `capture`: exige `capture` Linux `Live` (WaylandPortal o PipeWire + ALSA).
- `gpu-encoder`: detección de GPU (`liucast_sys::detect_gpus`) y VA-API H.264
  `Verified` por smoke real de 3 frames con los parámetros pedidos
  (`VaapiSmokeReport` con NAL SPS/PPS/IDR/P, keyframes y bytes).
- `tls`: handshake TLS 1.3 fail-closed real contra `rtmps://host:port` con
  verificación de cadena; rechaza `rtmp://`.
- `policy`: RAW/sintético bloqueado salvo flag de test.

No prueba: publish real, encoder de audio real con el flujo de red, ni FFI Blood
en Windows.

### 4.3 Módulos de plataforma con estado real

Fuente real: `crates/ui-core/src/modules/{twitch,youtube,tiktok,rtmp,srt}.rs`
(`UiModuleKind::ALL`, `UiModuleStatus::registry()`), `crates/platform/src/lib.rs`.

| Módulo | `UiModuleState` actual | Detalle en código | API oficial verificada y limitaciones reales |
|---|---|---|---|
| **Twitch** | `Live` (derivado de `TransportProtocol::Rtmp` `Live`; el detalle dice *"OAuth + RTMP/RTMPS + IRC chat (WSS/TLS 1.3; simulated tests only); real publish not validated"*) | `PlatformKind::Twitch`: `rtmp://live.twitch.tv/app`, OAuth Twitch, `ApiAccess::Public`, RTMPS sí | Ingest RTMP `rtmp://<ingest>/app/<stream-key>` (p. ej. `sfo.contribute.live-video.net`), *Get Ingest Server API*, *Get Stream Key API*, `bandwidthtest=true`. OAuth `id.twitch.tv/oauth2/authorize`; scopes: `channel:manage:broadcast` (info/markers/tags), `channel:read:stream_key`, chat `user:read:chat`/`user:write:chat`/`channel:bot`/`user:bot` o IRC `chat:read`/`chat:edit`, EventSub para alertas (`bits:read`, `channel:read:redemptions`). **No hay endpoint de donaciones** en la API de Twitch (solo Bits/cheers vía EventSub). Chat IRC implementado en `platform::twitch_chat` (WSS `wss://irc-ws.chat.twitch.tv:443` o `irc://irc.chat.twitch.tv:6697`). |
| **YouTube** | `Live` (mismo gate RTMP; detalle *"OAuth + RTMP/RTMPS + liveChatMessages polling (simulated tests only); real publish not validated"*) | `PlatformKind::YouTube`: `rtmp://a.rtmp.youtube.com/live2`, OAuth YouTube, `Public`, RTMPS sí | Ingest manual RTMP + stream key. YouTube Data API v3 Live Streaming API: recursos `liveBroadcast`, `liveStream`, `liveCuepoint` (list/insert/update/bind/transition/insertCuepoint/delete) con OAuth de la cuenta dueña del canal y API habilitada; el primer live streaming del canal puede tardar hasta 24 h en habilitarse. Scopes de YouTube Data API (p. ej. `youtube.force-ssl`): confirmar en Cloud Console. Chat implementado en `platform::youtube_chat` (`liveChatMessages.list`, `part=id,snippet,authorDetails`, Bearer, `pollingIntervalMillis`, backoff 403/429/5xx). |
| **TikTok** | `Contract` (detalle: *"Live API and ingest require TikTok approval"*) | `PlatformKind::TikTok`: ingest `""`, OAuth TikTok, **`ApiAccess::RequiresApproval`**, RTMPS sí | **No se asume acceso público.** El producto Live API no aparece en el índice público de productos de TikTok (Share Kit, Login Kit, Content Posting API, Research, Display, etc.); la página Live requiere login/contrato (401/404 en consulta pública). El flujo OAuth (`tiktok.com/v2/auth/authorize/`, `open.tiktokapis.com/v2/oauth/token/`) existe en código, pero el scope de Live depende de aprobación. |
| **RTMP** | `Live` (derivado del transporte) | `PlatformKind::Rtmp`: `rtmp://localhost/live`, sin OAuth | Ingest genérico con clave manual; sin validación contra ingest real. |
| **SRT** | `Contract` (detalle del transporte SRT) | `UiModuleKind::Srt` deriva de `TransportProtocol::Srt` | Ninguna de las tres plataformas ofrece ingest SRT público en su documentación de streaming; SRT es transporte genérico autoalojado. |

Consideraciones de honestidad de la UI:

- Los módulos `twitch`/`youtube`/`rtmp` muestran `EN VIVO` porque el transporte
  RTMP está en `Live`, **no** porque haya una sesión de emitir validada. El
  detalle visible lo aclara.
- `platform::GenericConnector` valida y planifica **offline**; no hace llamadas
  de red. Las credenciales viven en el llavero (`SecretKey::{TwitchStreamKey,
  YouTubeStreamKey, TikTokStreamKey, GenericStreamKey}`); la UI permite
  guardarlas con `liucast platform save-key --platform P --stream-key KEY`
  (el valor nunca se imprime).
- OAuth: `auth::{OAuthProvider, PkcePair (S256), AuthorizationRequest,
  OAuthClient, SystemOAuthClient, LoopbackReceiver, OAuthTokenStore}`; tokens en
  `SecretKey::{OAuthAccessToken, OAuthRefreshToken, *OAuth*}`; solo loopback
  para HTTP plano.

### 4.4 Criterios de aceptación pendientes (no cumplidos aún)

| Criterio de éxito | Estado verificable |
|---|---|
| Persona nueva graba en < 1 min | `liucast ui` + F5/GRABAR lanza `record-live` real (Linux, requiere consentimiento del portal); no medido con usuario nuevo. |
| 1080p60 durante 1 h sin desincronizar y < 0.1 % drops | **No verificado**: solo 10 s a 2560x1440@30 con 0 drops y offset −6 ms; sin compensación de deriva (§2.2). |
| Fallo de red no detiene grabación local | **Probado** con sinks falsos (`reconnect_mkv` test): 16:9 y MKV local siguen mientras 9:16 reconecta; no contra un ingest real. |
| Claves/tokens en llavero, nunca en texto plano | **Implementado y probado** (`liucast-secrets`: Linux keyring syscalls, Windows Credential Manager; logs redactados). |

---

## 5. Resumen Implementado / Contrato / No implementado

| Área | Implementado | Contrato | No implementado |
|---|---|---|---|
| Codecs/bitstream | H.264/H.265/AV1/VP9 headers (avcC/hvcC/av1C/vpcC), AAC-LC encoder real, AAC ASC/ADTS, OpusHead/OpusTags, FLAC STREAMINFO, PCM, Annex-B↔AVCC | Opus encoder (CELT/SILK), FLAC encoder | — |
| Encoders | VA-API H.264 Linux (`Live`), software RAW/PCM/AAC-LC, Rust `detect_gpus` | Vulkan Video, V4L2 M2M, NVENC, AMF, QSV, MediaFoundation, DXGI (`Detected`/`Contrato`) | Sesiones reales de todos los hardware excepto VA-API H.264 |
| Captura | WaylandPortal+PipeWire, PipeWire directo, DRM/KMS, ALSA, sintética, DXGI Desktop Duplication, WASAPI | V4L2, WGC | Captura Wayland nativa sin portal; ejecución nativa Windows de DXGI/WASAPI |
| Contenedores | MKV (EBML streaming unknown-size, clusters inmediatos, parser tolerante a truncamiento), FLV H.264/AAC, fMP4 fragmentado por keyframes con `flush_fragment` y `parse_fmp4` (init/moof/mdat todas las familias), packetizer | — | Cues/SeekHead/Duration MKV; `sidx`/`mfra` fMP4; FLV otros codecs |
| Transporte | RTMP protocolo, RTMPS TLS 1.3 Linux, sink/FLV, reconexión/backoff | SRT (paquetes/handshake), WHIP (SDP/HTTP) | Sesiones SRT/WHIP (ICE/DTLS/SRTP), MoQ/QUIC, publish RTMP real validado |
| Stream/grafo | `MultiStream`, doble lienzo, `DropOldest`+resync IDR, `DropCounters`, `ReconnectPolicy`, `scale_rgba` (delegado a `crates/video`), `liucast-graph` (`Graph`, presets `local-mkv-1min`/`16:9-twitch`/`dual-16x9-9x16`, validación DAG, JSON determinista y `.lcg` v2 con migración JSON v1), `compile_with_availability` → `BranchPlan` por rama (16:9 obligatoria, 9:16 opcional), flags `[B][M][S]` por nodo, `GraphRunner` con métricas por nodo/rama y estados de caché, `GraphRunner::new_carrying` y hot-swap atómico en `StudioController` (`hot_swap_graph`/`apply_graph_edit`, rollback y métricas conservadas), integración `--bypass-node/--mute-node/--solo-node`/`--graph` y degradación 9:16 en `record-live` | Scheduler de medios con presupuestos de tiempo por nodo, ejecución real de conversiones de puerto desde el grafo, ring lock-free/Arc en broadcast | — |
| Vídeo | `crates/video`: BT.709/BT.2020 L/F, Bayer 4x4/8x8 + ruido, alpha premultiplicado, crop/scale bilineal/bicúbico, NV12, AVX2/SSE4.1/NEON bit-exacto, `compose_dual` 16:9+9:16 determinista, `liucast video-smoke` | Escalado nearest/bilinear/bicúbico SIMD y composición GPU/DMA-BUF zero-copy | Pool de frames del `Compositor`, 10-bit/P010 BT.2020 |
| Control/UI | `StudioController`, `UiCore`, `UiCoreSnapshot`, `NativeBackend` X11/Win32/headless, renderer retro 960x540, modo dual Rapido/Nodos (Tab/F6), seleccion multiple (Ctrl/Shift+clic), marquee, desconexion rapida (Alt+clic), snap 24px, paleta/busqueda por categoria, miniaturas bitmap por nodo, inspector contextual con controles por clase de nodo, Bayer 4x4 en UI, barra inferior dividida (mezclador izq., telemetria der. con CPU/GPU/ENC/FPS/DROPS/BITRATE/SALIDAS), F1–F5/1–2/Supr, config modal, layout JSON, `liucast ui` | Render compuesto de widgets sobre vídeo, Wayland nativo, edición completa de propiedades | — |
| Auth/secretos | OAuth PKCE/S256, loopback, `SystemOAuthClient` HTTPS, llavero Linux/Windows, redacción | — | Llamadas OAuth reales con credenciales del usuario no ejecutadas |
| Blood | Sonda FFI bidireccional, callbacks, hilos, traps, staticlib Linux, loader DLL Windows | `blood/core` reglas puras; ABI de negocio `abi_version/create/destroy/dispatch/poll_events/snapshot` | DLL Blood en Windows (bloqueada por `liucast_host_emit`) |
| Diagnóstico | `liucast-log` (`LIOCAST_LOG`, `LIOCAST_LOG_FILE`, panic hook con backtrace, `flush` inmediato, redacción) | — | — |

Referencias: `README.md`, `HANDOFF_OPT.md` (en la raíz de `liucast/`),
`docs/blood-rust-boundary.md`, `docs/phase1.md`–`phase3.md`
(históricos de legacy, no estado actual del workspace portable).
