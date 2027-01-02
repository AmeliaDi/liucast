# Changelog

Todos los cambios relevantes de LiuCast. El workspace sigue una sola versión
(`[workspace.package].version`) y los tags `vX.Y.Z` disparan
`.github/workflows/release.yml`, que ejecuta `xtask verify`, `xtask matrix`,
`xtask package` y publica los artefactos en el release de GitHub.

## [Unreleased]

### Motor, estudio y transporte

- DAG tipado con planificación en Blood, macros jerárquicas serializables y
  validación de ramas y puertos. OBS se usa solo como referencia de comportamiento.
- Studio Lite sustituye el prototipo anterior como shell nodal por defecto:
  perfiles, historial, PREVIEW/PROGRAM, inspección de cables y CUT limitado a
  cambios compatibles. La maqueta `--blood-design` se mantiene aparte.
- Widgets reactivos con perfiles, máscaras y efectos acotados; políticas de
  pacing, replay y construcción de contenedores compartidas con Blood. Simulcast
  RTMPS con recuperación por destino y prueba de failover GPU por inyección.
- OAuth local con restauración, renovación y borrado explícitos, y entrada
  manual de claves enmascarada. Ingesta H.264/AAC por RTMP/RTMPS verificada en
  loopback y ACK durante lecturas fragmentadas; sin emisión real a proveedores.
- Workflow manual de runtime Linux/Windows x64 y ARM64. El enlace cruzado no
  acredita ejecución nativa en Windows ARM64 ni pérdida física de GPU.

### Pendiente

- Rediseño visual completo desde cero, sin estética pixel art ni retro. Ni
  Studio Lite ni la maqueta Blood constituyen el diseño final.
- Autoría de macros tipadas desde Studio, reconexión incremental del DAG durante
  grabación real y objetivo del 50 % de código de producción en Blood.

### Añadido

- **Captura de webcam V4L2 (YUYV por mmap):** `crates/capture/src/linux/v4l2.rs`
  abre `/dev/videoN` vía `ioctl` sin dependencias externas (mismo patrón FFI que
  `drm.rs`), pide `V4L2_PIX_FMT_YUYV`, negocia 4 buffers con `VIDIOC_REQBUFS`/
  `QUERYBUF`/mmap, y `next_frame` convierte YUYV→RGBA8 (BT.601 rango completo) en
  el `VideoCaptureSource` `V4l2Source`. `enumerate_devices` lee
  `/sys/class/video4linux/video*/name`; `liucast_capture::list_video_devices`
  expone `(ruta, nombre)`. Se registra `V4l2Backend` (Live cuando hay
  `/dev/video*`) en `crates/capture/src/linux/mod.rs`, un nodo nuevo
  `CaptureNodeKind::V4l2Webcam` (`WEBCAM V4L2`, backend `V4l2`, salida RGBA8) en
  `crates/graph`, y `--video-source v4l2` con `--v4l2-device PATH` en
  `record-live`. El inspector muestra un selector `WebcamDevice` que recorre los
  dispositivos enumerados (`set_available_webcams` alimentado en cada `poll`).
- **Navegación de la paleta con flechas:** con la paleta abierta, `↑`/`↓`
  mueven el resaltado (`UiEvent::PalettePrev`/`PaletteNext` →
  `palette_scroll`) y `Enter` añade la fila seleccionada
  (`PaletteAddSelected`); `Key::Up`/`Key::Down` mapeados desde X11
  (`0xff52`/`0xff54`) y Win32 (`0x26`/`0x28`). `nodal.rs` dibuja la fila activa
  con fondo de acento y desplaza la lista para mantener el cursor visible, sin
  perder el objetivo de clic (`GraphPaletteAdd`) de la fila resaltada.
- **LUT 1D/3D `.cube`, chroma key / luma key y cadena de filtros en `record-live`:**
  `crates/video/src/lut.rs` parsea `.cube` 1D/3D en Rust puro (`parse_cube`,
  `Lut`, `LutSpace::{Log,Rec709}`, `apply_lut_frame`,
  `apply_lut_frame_with_effects`, `LutCache`) con interpolación tetraédrica o
  trilinear, intensidad 0–100 %, validación estricta de tamaño/NaN/Inf y
  caché de tabla en memoria. `crates/video/src/key.rs` implementa
  `ChromaKeyConfig` (`similarity`/`smoothness`/`spill_suppression`/
  `luma_preserve`/`clip_black`/`clip_white`/`MASK_VIEW`, `parse_hex_color`),
  `LumaKeyConfig`, `apply_chroma_key`, `premultiply_keyed_frame` y
  `solid_frame`; el alpha keyed se aplana a negro opaco antes de NV12 para no
  dejar halos en `16:9` ni `9:16`. `crates/video/src/pixel.rs` añade
  `expand_padding_byte` (BGRX/RGBX), `rgba_to_p010`/`p010_to_nv12` y
  `p010_to_nv12` declarado (el 10-bit real en VA-API sigue `Unsupported`
  honesto). `crates/video/src/color.rs` cubre `BT709_LIMITED`/
  `BT709_FULL`/`BT2020_LIMITED`/`BT2020_FULL` con transferencias
  `Sdr`/`Pq`/`Hlg` y metadatos en SPS H.264/H.265/AV1
  (`*_config_with_color` en `crates/codec`).
- **`record-live` con filtros de vídeo:** `RecordLiveOptions` y el parser
  aceptan `--lut PATH`, `--lut-intensity`, `--lut-space-in|out log|rec709`,
  `--lut-order antes|despues`, `--lut-tetra si|no`, `--chroma-key
  green|verde|blue|azul|#RRGGBB`, `--key-similarity|smoothness|spill|luma-preserve`,
  `--key-clip-black|white`, `--key-mask-view`, `--luma-key`,
  `--luma-threshold`, `--transfer sdr|pq|hlg`, `--colorspace bt709|bt2020`,
  `--range limitado|completo`, `--dither si|no`, `--noise si|no` y
  `--bayer 4x4|8x8` (documentados en `--help`). `FilterChain`/`LutStage`
  construyen la cadena a partir de CLI > parámetros de nodos `LUT`/`CHROMA KEY`/
  `COLOR/TRAMA` > defaults, aplican LUT/key/color/dither/ruido antes o después
  de la conversión NV12 (`apply` + `flatten_keyed`, `encoder_effects()`) y
  degradan honesto en frames no 4-byte con un `warn` único. La UI traduce los
  nodos activos del grafo a flags (`recording_filter_arguments`, Linux) al
  lanzar `record-live`.
- **Grafo y UI:** `FilterKind::{Lut,ChromaKey}` en `crates/graph` con puertos
  `VIDEO_IN`/`VIDEO_BGRA_OUT`, `GraphNode::{param,set_param,remove_param}`,
  `Graph::{node_param,set_node_param}`; `NodeParams` de `ui-core` amplía
  `colorspace,range,bayer,noise,noise_intensity,transfer,lut_file,
  lut_intensity,lut_space_in,lut_space_out,lut_order,lut_tetrahedral,
  lut_compare,key_color,key_similarity,key_smoothness,key_spill,
  key_luma_preserve,key_clip_black,key_clip_white,key_mask_view,luma_key,
  luma_threshold`; el inspector pinta las filas de `FORMAT/COLOR`, `LUT` y
  `CHROMA_KEY`; `ChromeState{dither_enabled,noise_enabled,noise_seed}` viaja en
  el snapshot.
- **Tests:** `liucast-app` 7 (`parser_accepts_video_filter_flags_and_rejects_bad_values`,
  `filter_chain_applies_identity_and_swap_luts_in_place`,
  `filter_chain_applies_chroma_key_luma_key_and_flattens_to_opaque_black`,
  `filter_chain_degrades_honestly_on_planar_frames`,
  `filter_chain_lut_order_despues_moves_effects_out_of_the_encoder`,
  `filter_chain_reads_graph_node_params_and_cli_wins`,
  `filter_chain_reads_lut_node_params_and_cli_overrides`), más
  `recording_filter_arguments_translate_graph_nodes_and_chrome_toggles`
  (`main.rs`), además de los tests de `video` (LUT/color/key/pixel),
  `codec` (`color.rs`) y `ui-core` (controles LUT/key).
- **Viewport adaptable y monitor de previsualización en vivo en la UI:**
  `liucast-ui` arranca con base `1280x720` (`WIDE_WIDTH`/`WIDE_HEIGHT`,
  `MIN 960x540`, `MAX 3840x2160`, `layout_for`/`render_ui_sized`) y conserva
  exactamente el render compacto `960x540` que fijan los tests históricos. La
  ventana X11 crea `PMinSize` 960x540 y rehace la imagen en `ConfigureEvent`;
  Win32 atiende `WM_SIZE`; el modo headless no cambia. `[GRABAR]` (MKV/fMP4
  local, 1 clic, sin login) queda separado de `[EMITIR]` (`can_emit` ya no
  depende de `recording`).
- **Monitor dual 16:9 + 9:16:** `draw_rapido_center` pinta en wide un monitor
  `PREVIA/PROGRAMA 16:9` y un visor `9:16` (~30 %) con zonas seguras; solo el
  visor editable publica `Widget`/`Grip`. `draw_preview_monitor` hace blit
  nearest del último frame real (`PreviewSource::Real`), patrón dither
  etiquetado (`Mock`) o `SIN SENAL` (`None`). Se corrige el orden de pintado
  de `paint_monitor` (el marco ya no borra el preview) separando
  `paint_canvas_safe_area` de `paint_canvas_frame`.
- **Preview real desde el pipeline:** `record_live::PreviewSink` publica
  frames 640x360 / 360x640 (`downscale_frame_to_rgb` box-average para
  `Rgba8`/`Bgra8`/`Nv12`/`Yuv420p`/`P010`, throttle 100 ms, swap de buffers) y
  barras de audio en el nodo 2; `RecordLiveHandle::preview()` los expone y
  `UiRecording::poll` drena cada ~100 ms hacia `UiCore::set_preview_frame`.
  `run_pipeline` conserva su firma vía `run_pipeline_with_preview`.
  `Paint::bitmap` en el renderer nodal interpola bilinealmente al escalar
  el preview al rectángulo del monitor.
- **Thumbnails cacheados por nodo:** `liucast-graph::NodeThumbnail` (máx.
  12x10), `GraphRunner::{record_thumbnail, thumbnail, thumbnails}` (el
  hot-swap conserva los nodos supervivientes), `StudioController::{record_node_thumbnail,
  graph_thumbnails}` y `UiCore::{set_node_thumbnail, node_thumbnail}`;
  `draw_node_thumbnail` dibuja la caché en blit puro o cae al bitmap estático.
- **Tests:** `wide_layout_1280x720_paints_hits_and_monitors`,
  `preview_monitor_blits_real_frame_and_labels_mock`,
  `node_thumbnails_override_static_bitmap`,
  `canvas_switch_16_9_and_9_16_updates_editable_monitor`,
  `resize_keeps_hitmap_coherent` (`liucast-ui`),
  `preview_sink_downscales_all_pixel_formats_and_swaps_buffers` y
  `preview_sink_publishes_audio_bars_for_the_microphone_node` (`liucast-app`).
- **Tests de combinaciones de nodos:** `all_capture_filter_widget_output_combinations_validate`
  y `all_node_kinds_have_labels_ports_and_names` (`liucast-graph`) ejercitan
  todas las rutas Capture×Filter×Widget×Output con validación completa.
- **Panel izquierdo modular (ESCENAS / CAPAS / AGREGAR):** `liucast-ui-core`
  gana CRUD de escenas (`create_scene`, `duplicate_scene`, `begin_rename_scene`,
  `scene_rename_char`/`backspace`/`commit`), vínculo capa↔nodo
  (`link_layer_node`/`unlink_layer_node`, `[N]` en cada capa) y la paleta de
  nodos `NODE_PALETTE` (16 entradas: capturas, filtros, widgets y salidas) en
  dos columnas compactas y en rejilla `NODOS:`; los eventos nuevos son
  `CreateScene`, `DuplicateScene`, `BeginRenameScene`, `SceneRenameChar`,
  `SceneRenameBackspace`, `SceneRenameCommit`, `LinkLayerNode` y
  `UnlinkLayerNode`.
- **Inspector contextual completo por tipo de nodo:** `NodeParams`
  (`value_for`/`set_value`/`step_control`/`toggle_control`/`cycle_control` con
  clamps) + labels en español (`format_label`, `scale_label`,
  `colorspace_label`, `range_label`, `bayer_label`, `color_label`,
  `codec_label`) y `inspector_rows(kind)` con las filas reales de cada tipo:
  entradas de vídeo (`PANTALLA`/`PIPEWIRE`/`CAMARA`/`DRM`: fuente, resolución,
  FPS, formato, `crop`, escala, rotación), audio (`ALSA`/`MIC`/`SISTEMA`:
  dispositivo, ganancia, mute, noise gate, soft limiter, sidechain ducking),
  filtros (`COLOR`/`TRAMA`: BT.709/BT.2020, rango limitado/completo, Bayer
  4x4/8x8, ruido ON/OFF + intensidad, bypass), widgets (`CHAT`/`ALERTA`/
  `DONAC`/`METRIC`/`TEXTO`/`IMAGEN`/`CAMARA`: texto, X/Y, ancho/alto,
  opacidad, color/borde, snap a zonas seguras, `PROBAR` mock) y salidas (`MKV`,
  `TWITCH`, `YOUTUBE`, `TIKTOK`, `RTMP`, `SRT`: códec, bitrate, FPS, IDR,
  estado honesto `Live`/`Contract`/`Unavailable` y `PREFLIGHT`). Cada cambio se
  enruta por `StudioController::set_node_param` (camino atómico
  `apply_graph_edit`→`hot_swap_graph` con rollback) y nunca interrumpe la
  grabación activa.
- **Controles reales en la UI:** `UiHit::InspectorRow(control, action)` +
  `InspectorRowAction::{Dec,Inc,Toggle,Cycle,Focus,Trigger}` pintan Step
  (`-`/`+`), Toggle, Cycle (`LABEL: VAL >`), Text (campo con outline de foco)
  y Trigger (`PROBAR`/`PREFLIGHT`) con valores formateados (`%`, `dB`,
  `{w}x{h}`, `fps`, `deg`, `SI/NO`, `x{n}`, `{}k`, `{}f`, `OK/PEND`);
  `interaction.rs` añade `Key::Enter`, el modo de renombrado de escena
  (`sync_flags` pasa a 3 argumentos) y los brazos de todos los hits nuevos.
- **Tests:** `ui-core` 7 nuevos (params/clamps, labels, `inspector_rows`,
  `commit_node_param`, escenas, vínculo capa-nodo), `ui` 5 nuevos
  (`scene_crud_controls_are_hittable_and_rename_shows_text`,
  `add_node_grid_after_palette_emits_palette_add`,
  `layer_row_shows_linked_node_and_link_button_is_hittable`,
  `inspector_rows_render_real_controls_outside_the_legacy_set`,
  `inspector_row_actions_map_to_node_param_events`) +
  `dump_ui_bmps_for_visual_review` (`#[ignore]`), `interaction` 1 nuevo
  (`scene_renaming_owns_characters_and_enter_commits`); 546 passed / 0 failed /
  12 ignored en CI simulada.
- **Mezclador MASTER/SOLO/ganancia y telemetría de memoria:** `liucast-ui-core`
  añade `AudioChannel::Master` (nivel derivado de los canales audibles; su mute
  silencia todos), `UiCoreEvent::{ToggleSolo, ChannelGainDelta}` y
  `UiCore::{set_solo, toggle_solo, adjust_gain, set_audio_level}`; el snapshot
  expone `master_muted`/`master_solo`/`master_gain_db`/`master_level` y
  `rss_kb`/`vram_used_bytes`/`vram_total_bytes`. `liucast-ui` pinta un
  mezclador de 3 filas (`MIC`, `SISTEMA`, `MASTER`) con 8 segmentos de vúmetro
  real, `[MUTE]`, `[SOLO]` y `-/+` de ganancia, y una línea `RSS xMB | VRAM
  u/tMB`. `crates/sys` añade `rss_kb()` y `vram_used_total_bytes()` (Linux;
  `None` en otros objetivos), muestreados a 1 Hz por la app.
- **Métricas de grabación en vivo en la UI:** `RecordingMetrics{fps,
  bytes_written, packets_dropped, bitrate_bps, encoder}` y
  `UiCore::{set_recording_metrics, clear_recording_metrics}`; `record_live`
  publica a 1 Hz fps medido, bytes escritos, bitrate delta, descartes y
  etiqueta de encoder (`VAAPI`) vía `PreviewSink::publish_live_metrics`; la
  barra de telemetría muestra esos valores reales mientras hay grabación
  activa.
- **Tarjetas de `SALIDAS` sin texto cortado:** `wrap_words()` parte por
  palabras en hasta 3 líneas (`MODULE_H = 60`) y `node_type_label_es()`
  etiqueta tipos de nodo en español; `transport::protocol_statuses()` y los
  módulos de plataforma pasan sus descripciones a español.
- **Tests nuevos (9):** `recording_metrics_publish_live_samples_and_clear_on_stop`,
  `master_bus_derives_level_and_solo_and_gain_clamp`,
  `system_telemetry_stores_rss_and_vram_samples` (`ui-core`),
  `rss_and_vram_samples_are_sane_when_available` (`sys`),
  `mixer_meters_reflect_real_levels_and_telemetry_reports_memory`,
  `telemetry_line_uses_live_local_metrics_while_recording`,
  `module_detail_wraps_at_word_boundaries_without_cutting_words` (`ui`),
  `preview_sink_exposes_mic_peak_even_when_thumbnail_is_throttled`,
  `preview_sink_publishes_live_recording_metrics_with_encoder_label` (`app`).

### Corregido

- **Cancelación de grabación conserva el MKV:** si el pipeline se detiene con
  un MKV usable (`parse_mkv` ≥ 2 bloques), `RecordLiveHandle::start` devuelve
  `Ok("grabacion guardada: <ruta> (<MB> MB) | aviso: <error>")` y registra
  `warn` en lugar de fallar; solo devuelve `Err` si no queda un MKV usable.
- **Throttle de avisos de cola llena:** `capture::linux::{alsa,pipewire}` y
  `capture::windows::{dxgi,wasapi}` registran el aviso solo en el primer
  descarte y cada 120 (`dropped_total=`), evitando inundar `LIOCAST_LOG`
  cuando el consumidor va lento.
- **CI sin portal/ALSA/DRM:** los tests de `liucast-graph` y
  `liucast-control` ya no dependen de la disponibilidad real del host. Se
  añade el oráculo determinista `liucast_graph::nominal_availability` (contrato
  de plataforma) y `Graph::port_statuses_with_availability`; los tests usan
  `plan_with_availability`/`compile_with_availability`/
  `port_statuses_with_availability` con ese oráculo. `StudioController` guarda
  el oráculo (`with_availability` para tests/previews; `new` sigue usando
  `node_availability`).
- **Test de reconexión intermitente:** `crates/app/tests/reconnect_mkv.rs`
  registra el `Instant` antes de publicar el contador de intentos y espera a
  que ambos estén visibles, eliminando la carrera en el test de backoff.

## [0.2.0] - 2026-12-28

### Añadido

- **Hot-swap atómico del grafo:** `StudioController::hot_swap_graph` y
  `apply_graph_edit` compilan el candidato (`execution_plan`) antes de publicar
  grafo, plan y runner; si falla, el estado previo queda intacto (rollback) y la
  grabación activa (`active`, encoder, `frame_seq`) no se toca. `GraphRunner::new_carrying`
  conserva los contadores por `node_id` (`evals`, `cache_hits`, tiempos y
  `drop_counters`) y la secuencia de frames; los ids nuevos empiezan a cero.
- **Archivo `.lcg` v2 y presets:** `Graph::to_lcg()`/`Graph::from_lcg()`
  (`LIUCAST-GRAPH 2` + JSON canónico determinista, migración transparente de
  JSON v1 sin cabecera, `SchemaVersion(N)` para versiones desconocidas) y
  `PRESETS = ["16:9-twitch", "dual-16x9-9x16", "local-mkv-1min"]` con
  `Graph::preset(name)` y `GraphError::UnknownPreset`.
- **CLI `liucast graph`:** `list-presets`, `preset NAME --output PATH.lcg`,
  `validate PATH` y `migrate INPUT [--output OUT]`. `liucast record-live --graph
  PATH.lcg` carga un grafo guardado (los flags `--bypass-node`/`--mute-node`/
  `--solo-node` se aplican encima).
- **UI:** `UiCoreEvent::ApplyGraphPresetByName(String)` y
  `UiCoreSnapshot.graph_presets`; un preset desconocido se rechaza con
  `preset rechazado: …` sin alterar el grafo.
- **Tests de caos:** swap válido/inválido, ciclo rechazado sin tocar estado,
  cambio de resolución de entrada y caída del sink 9:16 con la grabación 16:9
  continúa (`liucast-control`); presets, `.lcg` y herencia de métricas
  (`liucast-graph`); preset por nombre (`liucast-ui-core`); comandos `graph`
  (`liucast-app`).
- **Grabación dual 16:9 + 9:16 en `record-live`:** `--dual-output PATH`,
  `--dual-width`, `--dual-height` y `--dual-bitrate` abren una segunda sesión
  VA-API H.264 y un segundo `MultiStream` + `PacketRecorder` MKV independiente.
  El frame capturado se compone al lienzo vertical con `Compositor`
  (`liucast-video`), se convierte a NV12 y se codifica en su propio carril;
  una salida lenta no bloquea a la otra. Validado 5 min continuos a 1280x720 +
  720x1280 @30 fps con 0 drops y deriva A/V de -8 ms.
- **Captura seleccionable para pruebas:** `--video-source synthetic` y
  `--audio-capture alsa|synthetic` con fuentes sintéticas *paced* (30 fps de
  vídeo y bloques de 20 ms de audio sobre reloj monotónico real) para pruebas
  de estabilidad end-to-end sin portal ni ALSA.
- **Validación de sincronía A/V:** `validate_recorded_mkv` comprueba pistas,
  `CodecPrivate`, timestamps monótonos, contabilidad de paquetes y
  `av_first_offset_ms` / `av_last_offset_ms` / `av_drift_ms` (límite 100 ms).
  Se aplica al MKV landscape y al 9:16.
- **Métricas de memoria y rendimiento:** `record-live` muestrea RSS
  (`/proc/self/status`) y VRAM (`/sys/class/drm/card*/device/mem_info_vram_used`)
  a 1 Hz y reporta `rss_kb={start,peak,end}`, `vram_bytes={start,peak,end}`,
  `elapsed_ms` y `fps_effective`.
- **Estabilidad de UI headless:** `liucast ui --headless --mock --duration-ms N`
  ejecuta un bucle de 50 ms que publica eventos mock uno a uno
  (`UiCore::publish_next_mock_event`), construye el snapshot y muestrea RSS a
  1 Hz; falla si el RSS crece más de 8 MiB o `recent_events` excede su límite.
  Medido 60 s y 300 s con RSS estable (+64 kB) y 0 fugas.
- **Fuzzing básico de parsers:** corpus deterministas (LCG propio, sin
  dependencias) y tests de entradas malformadas en MKV (`liucast-mkv`), fMP4
  (`liucast-container`), RTMP AMF0/chunk/URL (`liucast-rtmp`) y TLS 1.3
  (`liucast-net::tls::fuzz`: records, handshake, AES-GCM, DER, curvas, RSA,
  X.509).
- **`CHANGELOG.md` y release automático:** el workflow de release crea o
  actualiza el release de GitHub con `gh release` tras subir los artefactos.

### Corregido

- `set_graph`, `recompile_graph` y `toggle_node_{bypass,mute,solo}` en
  `StudioController` pasan por el camino atómico sobre una copia candidata: un
  fallo de compilación ya no deja el grafo mutado a medias ni reinicia las
  métricas por nodo.
- **fMP4 `trun`:** el conteo de muestras se valida contra los bytes restantes
  (`checked_div`) para que una caja `trun` malformada no amplifique memoria.
- **AMF0:** profundidad máxima de anidamiento (`MAX_AMF_DEPTH = 32`) y rechazo
  limpio de estructuras abusivas.
- **RTMP chunk size:** límite `MAX_PEER_CHUNK_SIZE = 16 MiB` validado en
  `apply_peer_chunk_size`.
- **`record-live`:** el campo `audio` de la línea `record-live: ok` refleja la
  fuente real (`alsa`/`synthetic`) en lugar del literal fijo.
- **Filesystem de salida:** `validate_recorded_mkv` y `run_pipeline` aceptan
  `&Path` en lugar de `&PathBuf`.

### Cambiado

- Versión del workspace, paquetes Blood y `docs/ARCHITECTURE_SPEC.md` a
  `0.2.0`.
- `liucast ui --help` documenta `--duration-ms`; `record-live --help` documenta
  las opciones duales y de captura sintética.
- `HANDOFF_OPT.md` actualizado con la matriz, la medición de estabilidad
  prolongada (v0.2.0) y los nuevos `TODO(opt-hw)`.

### Limitaciones honestas de esta versión

- La prueba de estabilidad se ejecutó 5 min (300 s) a 1280x720@30 + 720x1280@30
  con fuentes sintéticas en Linux x64. No se ejecutó 1 h ni 1080p60; a
  1920x1080 + 1080x1920 el carril vertical cae a ~21.7 fps efectivos por coste
  CPU de la composición (no hay composición GPU todavía).
- La captura real de escritorio por portal requiere el diálogo interactivo de
  `xdg-desktop-portal` y no se probó en una sesión no interactiva; la prueba
  de estabilidad usa `--video-source synthetic --audio-capture synthetic`.
- El fuzzing es básico y determinista (sin `cargo-fuzz`/libFuzzer, por la
  restricción de dependencias); cubre parsers clave, no toda la superficie.
- Windows ARM64/x64 y Linux ARM64 siguen verificado solo por compilación
  (`xtask matrix`), sin ejecución nativa en esta versión.

## [0.1.1] - 2026-12-27

### Añadido

- **UI nativa interactiva X11/Win32** (`crates/ui`): render software retro
  960x540 con biseles, dithering Bayer y ruido conmutable; pestañas
  `ESCENAS`/`CAPAS`/`AGREGAR`, arrastrar/redimensionar widgets con snap a
  bordes/cuadrícula/zonas seguras 16:9-9:16, guardado de layout (`F1`), modal
  `CFG`, vista `RAPIDO`/`NODOS` (`Tab`/`F6`) y grabación real a MKV desde la UI
  (`F5`/`GRABAR`) en hilo aparte.
- **Vista de nodos:** grafo DAG tipado de `liucast-graph` con puertos
  `Video`/`Audio`/`Widget`/`Control`, cables ortogonales, subgrafos plegables y
  preset `local-mkv-1min`.
- **Encoder AAC-LC interno real** (`crates/codec/src/aac.rs`): 44.1/48 kHz,
  mono/estéreo, CBR 16–320 kbps, ADTS + AudioSpecificConfig y fixtures
  bit-exactos.
- **Módulos internos nuevos:** `crates/audio` (resampler con compensación de
  deriva, DSP: ganancia, soft limiter, noise gate, sidechain ducking),
  `crates/video` (BT.709/BT.2020 limitado/completo, Bayer 4x4/8x8, ruido,
  alpha premultiplicado, crop/scale bilineal/bicúbico, NV12, SIMD
  AVX2/SSE4.1/NEON), `crates/log` (trazas `LIOCAST_LOG` + panic hook con
  `flush`), `crates/graph`.
- **VA-API H.265/HEVC** además de H.264 en Linux; `vaapi-smoke --codec h264|hevc|av1`
  con detección honesta de entrypoints/profiles por render node.
- **TLS raíces del sistema en Windows** vía `crypt32` (`CertOpenStore`), y
  **captura Windows DXGI Desktop Duplication + WASAPI** compiladas para
  x64/ARM64.
- **DLL de Blood en Windows** (`blood/probe-win`, `cargo run -p xtask -- windows-dll`).
- **Chat de plataformas:** `twitch_chat` (IRCv3 sobre WSS/TLS 1.3 o IRC crudo),
  `youtube_chat` (`liveChatMessages.list` con Bearer, backoff 403/429/5xx) y
  puente local `tiktok_bridge` (no oficial).
- **fMP4 fragmentado** alineado a keyframes con `flush_fragment`, escritura
  incremental tolerante a cortes y tests de truncamiento con `ffprobe`.
- **Resiliencia de salidas:** `DropPolicy::DropOldest` con resync por keyframe
  y contadores de descarte por motivo.
- **Observabilidad:** `LIOCAST_LOG=trace|debug|info|error`,
  `LIOCAST_LOG_FILE`, panic hook con backtrace y trazas de FFI/VA-API/captura.

## [0.1.0] - 2026-12-26

### Añadido

- Base portable escrita solo en Blood 0.0.23, Rust y ensamblador, sin
  dependencias externas (25 crates internos iniciales).
- Workspace `liucast/` con `xtask verify` y `xtask matrix` (Linux x64/ARM64 y
  Windows x64/ARM64) y `xtask package` determinista.
- MKV, FLV y fMP4; RTMP/RTMPS/SRT/WHIP (transportes en distintos grados de
  implementación); OAuth PKCE con tokens en llavero; `hw-probe` con detección
  de GPU y perfiles 16:9/9:16; widgets con snap y bus mock; replay ring buffer.
- Paquetes iniciales `.deb` amd64/arm64 y `.exe` Windows x64/arm64 con
  `SHA256SUMS.txt`.
