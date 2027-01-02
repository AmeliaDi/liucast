# LiuCast — Bitácora completa de prompts y cambios

**Corte 2027-01-01 (liberación):** el árbol activo queda en
`hygiene/blood-030-conflicts` con el motor intacto, Studio Lite 1:1 oscuro,
ABI Blood v5/v11/v12/v13/v14 y `liucast diagnose`. Se purgó el ruido local
(builds, `qa-evidence`, clon sucio con tema claro/«Primer uso» y worktree
de rescate). El respaldo previo está en `/tmp/liucast-purge-backup.tar.gz`.
No se implementó deuda diferida ni se tocó el motor. El
[estado vigente](PROGRESO.md#estado-actual-y-siguientes-pasos) deja
pendiente el rediseño desde cero, sin pixel art ni estética retro. Las
instrucciones visuales anteriores son históricas.

> Documento de consolidación de **solo lectura** sobre el workspace
> `/home/marcy/Desktop/streamlabs linux blood`. Generado el 2026-12-28.
> Consolidado en `main` (fase 40): este archivo, `HANDOFF_OPT.md`,
> `PROJECT_CONTEXT_AND_PROMPTS.md` y `CHANGELOG.md` viven ahora en la raíz de
> `liucast/` dentro del repositorio.
>
> Fuentes contrastadas: historial `git` de `liucast/` (17 commits + el commit de
> consolidación en `main` y tag `v0.2.0`), `CHANGELOG.md`, `README.md`,
> `docs/ARCHITECTURE_SPEC.md`, `docs/blood-rust-boundary.md`,
> `docs/phase1.md`–`phase3.md`, `HANDOFF_OPT.md`,
> `PROJECT_CONTEXT_AND_PROMPTS.md`, `Cargo.toml`, salidas ejecutadas
> (`xtask verify`, `xtask matrix`, `bun test`, `gh release view`, `git status`)
> y evidencia de `qa-evidence/`.

---

## 0. Resumen ejecutivo del estado actual

| Dato | Valor verificado |
|---|---|
| Workspace | `liucast/` (30 crates internos; antes 25) |
| Stack | Blood 0.0.30 `#b47e811c` en el corte sano + Rust 2021 + contratos de ensamblador/`TODO(opt-hw)`; sin C/GTK/GStreamer ni dependencias externas en `Cargo.lock` |
| Versión de workspace | `0.2.0` (`Cargo.toml`); tags publicados en git: `v0.1.0`, `v0.1.1`, `v0.2.0` |
| Archivos Rust | 122 `.rs`; 619 atributos `#[test]` en `crates/` (conteo tras la fase 45; en la auditoría original eran 541) |
| Blood | 3 paquetes: `blood/core`, `blood/probe`, `blood/probe-win` |
| Marcadores de optimización | 85 `TODO(opt-hw)` en `crates/` + 22 referenciados en `HANDOFF_OPT.md` |
| Documentación | `CHANGELOG.md`, `README.md`, `HANDOFF_OPT.md`, `PROJECT_CONTEXT_AND_PROMPTS.md`, `BITACORA_PROMPTS_Y_CAMBIOS.md`, `docs/ARCHITECTURE_SPEC.md` (848 líneas) y `docs/blood-rust-boundary.md`, todos en la raíz de `liucast/` |
| Web | `liucast/web/` (tracked en el repo; `vercel.json` con `outputDirectory: "web"`, dominio `liucast.lol`) |
| Verificación de esta sesión | **Fase 45 (2026-12-29):** `cargo run -q -p xtask -- verify` → `verify: all checks passed` (self-test `2 tracks, 8 blocks, 20844 bytes`; Blood `check/test/lint` OK); `cargo run -q -p xtask -- matrix` → 4/4 targets PASS (`-D warnings`); CI simulada `cargo test --workspace -- --test-threads=1` → 603 passed, 0 failed, 12 ignored; `bun test` en `web/` → 30 pass, 0 fail (fase 40) |
| Git | Árbol activo: `hygiene/blood-030-conflicts` @ `357bd21`. `origin/main` = `ec4f7b2` (diverge). `main` local sigue en `2c2dc05`. Sin push en esta purga |
| Releases | `v0.1.0`, `v0.1.1` y `v0.2.0` publicados; `v0.2.0` lo genera `.github/workflows/release.yml` al empujar el tag (verify + matrix + package + `gh release create`) con los 4 paquetes y `SHA256SUMS.txt` |
| QA visual | `qa-evidence/` se purgó del workspace tras el respaldo; las capturas tracked siguen en `docs/capturas/` |
| UI en Linux | Ejecutada en esta sesión: backend `X11`, ventana mapeada, VA-API H.264 real en AMD Radeon RX 6600M (`renderD128`), módulos `twitch/youtube/rtmp=Live`, `tiktok/srt=Contract` |
| Herramienta Bun | Bun 1.5.0 disponible en el host; `bun test` de `web/` ejecutado (30 tests, 30 pass tras actualizar la regex de enlace a `v0.2.0`) |

El detalle de qué está **funcional de extremo a extremo**, qué es **contrato o
stub** y qué es **histórico** se conserva en `PROJECT_CONTEXT_AND_PROMPTS.md` y
`HANDOFF_OPT.md`; esta bitácora añade la secuencia completa de prompts y los
cambios acumulados.

---

## 1. Bitácora cronológica de prompts y cambios

> Los prompts se resumen de forma fiel; los repetidos (`continue`,
> `acontinue`, `apruebo`) se agrupan donde corresponden. La columna de estado
> distingue lo **verificado en esta sesión** de lo que procede de `CHANGELOG`,
> commits o documentación.

| # | Prompt (resumen fiel) | Cambios / resultado | Estado |
|---:|---|---|---|
| 1 | Actuar como ingeniero senior Rust/multimedia; leer repo; decir qué funciona, qué falta y qué cambiar; proponer plan antes de código. Núcleo Rust, Blood experimental; captura PipeWire/portal; comparar GStreamer vs FFmpeg; fases 1–6; honestidad TikTok; criterios de éxito; cambios pequeños con pruebas. | Inspección del repo y plan por fases; se detecta la base existente y se decide mantener el núcleo portable en Rust con frontera Blood sustituible. | Histórico de diseño |
| 2 | Renombrar `bloodstream` → `LiuCast`; núcleo en **Blood y Rust**; decidir qué parte va en cada lenguaje; Blood pre-alfa → fijar versión exacta del compilador; prueba pequeña Blood↔Rust bidireccional; interfaz clara; mismas fases/criterios. | Se fija Blood `0.0.23`; se define la frontera ABI (`docs/blood-rust-boundary.md`), sonda bidireccional y paquetes `blood/probe`, `blood/core`. | Verificado en docs y código |
| 3 | «recuerda mantener blood y rust. adelante. apruebo todo» | Continuación e implementación de la base portable. | Histórico |
| 4 | «aprobadisimo avanza a lo siguiente» | Avance de fases sobre la base. | Histórico |
| 5 | Prompt de afinación: solo Blood/Rust/Assembly; cero dependencias externas; auditar repo; HAL OS/arch; portabilidad `x86_64`/`aarch64` para Linux/Windows; tests; encapsular hardware con `// TODO(opt-hw)`; entregar `HANDOFF_OPT.md`. | Base portable: workspace de crates internos, `xtask` (`verify`/`matrix`/`package`), HAL, `sys`, `blood`, `secrets`, `net`, `rtmp`, `mkv`, `container`, `encoder`, `capture`, `stream`, `transport`, `auth`, `control`, `media`, `hw-probe`, `platform`, `widget`, `replay`, `ui-core`, `ui`, `app`. Commits `835b2aa`, `8a72f9a`, `9345f9c`. | `xtask verify`/`matrix` PASS; base en git |
| 6 | «apruebo date.» | Inicio de implementación aprobada. | Histórico |
| 7 | Completar arquitectura y funcionalidad real: codecs H.264/H.265/AV1/VP9 y AAC-LC/Opus/FLAC/PCM; backends Linux (VA-API, Vulkan, V4L2/M2M) y Windows (Media Foundation/DXGI/NVENC/AMF/QSV) con fallback honesto; multistreaming 16:9+9:16; captura modular; RTMP/RTMPS/SRT/WHIP; MKV/FLV/fMP4; OAuth/llavero; tests y `HANDOFF_OPT.md`. | Expansión de `crates/codec`, `encoder`, `capture`, `audio`, `stream`, `transport`, `container`, `auth`, `control`, `app`; encoders/headers/muxers y estados `Live`/`Contract`/`Unavailable`; commit `b677000` («release packaging, TLS 1.3, VA-API, real capture and preflight»). | Commits + docs; verificación actual PASS |
| 8 | Arquitecto de sistemas/producto: `hw-probe` eficiente; conexión fácil a Twitch/TikTok/YouTube/RTMP; widgets snap/drag; pipeline de grabación con ring buffer; hitos H1/H2/H3; declarar stub vs funcional; devolver árbol, contrato de widget/perfil y checklist. | Se consolida el modelo de perfiles HW, widgets y buses de eventos; se documentan contratos. | Contratos + implementación posterior |
| 9 | «a ok ok si ya existe entonces solo haz lo faltante.» | Se completa lo ausente sin reescribir lo existente. | Histórico |
| 10 | Auditoría de solo lectura para crear `PROJECT_CONTEXT_AND_PROMPTS.md` con resumen, mapa de módulos, verificación, catálogo `TODO(opt-hw)`, bitácora/prompts y riesgos. | Archivo `PROJECT_CONTEXT_AND_PROMPTS.md` (798 líneas), hoy en la raíz de `liucast/` dentro del repo. | Archivo existente; verificado |
| 11 | Crear la webpage retro 1985–1998 (biseles, dithering, ruido ON/OFF; sin degradados morados/vidrio/bordes redondeados), usar Bun si falta; destacar Blood+Rust y compatibilidad multiplataforma. | Proyecto web estático en `liucast/web/` (`index.html`, `styles.css`, `app.js`, `layout.js`, `serve.js`, fuentes OFL, `og-image.png`, tests `test/*.test.js`) y commit `87f0f45`; también existía un repo separado `liucast-web/` (remoto `AmeliaDi/liucast-web.git`, commit `97b4972`). | Código web y commits; `bun test` ejecutado en la fase 40 (30 pass) |
| 12 | «dejalo listo para hacer push a github su main y que en vercel aparezca la pagina web… https://github.com/AmeliaDi/liucast.git» y «haz el push en main todo, todo limpio». | Configuración `vercel.json` (`outputDirectory: "web"`) en el repo; sitio restaurado en `web/` (commit `1b48cd5`); enlaces de descarga (commit `742b86b`) y banners/badges (commit `201356b`). El push lo realizó el usuario/entorno en commits posteriores; `origin/main` coincide con `HEAD` en esta sesión. | Verificado en git y `vercel.json` |
| 13 | Implementar la capa de UI sobre `StudioController` (respetando `verify`/`matrix`): `liucast-ui-core` con estado, snap 16:9/9:16, dithering/ruido conmutable y bus mock; backends nativos Linux/Windows con fallback; módulos Twitch/YouTube/TikTok/RTMP/SRT con estados explícitos; release actualizado; web solo promocional; mantener web en el repo (dominio `liucast.lol`) y todo en `main`. | Commits `5279437` (UI nativa X11/Win32, `ui-core`, cifrado/NV12 acelerados), `d4f72ab` (módulos de plataforma separados, fallback headless seguro y v0.1.1), `14adb14` (`fix(capture)`), `9b6cc4b`/`5e9d657` (CI Blood 0.0.23); web con enlaces de descarga y despliegue. | Compila y verifica; runtime UI probado en Linux |
| 14 | Pulir webpage y añadir links de descarga; `.ok` contiene token Vercel y cadenas de BD (no se reproducen aquí). | Enlaces de descarga por plataforma en `web/` (commit `742b86b`), README con tabla de descargas y `SHA256SUMS.txt`; `liucast/dist/` con artefactos 0.1.1 y 0.2.0. | Web y artefactos presentes; `.ok` fuera del repo |
| 15 | Actualizar README de GitHub y añadir imagen relacionada con Blood. | `docs/banner.svg` y `docs/badges.svg` referenciados en `README.md` (commit `201356b`). | Verificado en README |
| 16 | «corramos la versión de linux x64 como prueba» / «corre la prueba en linux» / «crasheo y no mostraba bien la UI». | Diagnóstico y ejecución real posterior: la UI actual arranca en Linux con backend `X11` y VA-API; se generaron logs `target/ui-run.log`, `target/ui-stdout.txt`, `target/ui-stderr.txt` y captura `target/ui-capture.png`. | **Verificado en esta sesión** |
| 17 | Ingeniero de debugging/observabilidad: `LIOCAST_LOG=trace|debug|info|error`, `LIOCAST_LOG_FILE`, panic hook con flush/backtrace, trazas FFI/kernels/drivers/colas/UI, reproducir y clasificar crashes, repro mínimo y corrección quirúrgica. | Crate `crates/log` (`LIOCAST_LOG`, `LIOCAST_LOG_FILE`, panic hook), instrumentación en FFI/VA-API/captura/UI (commits `b677000`, `742e303` y trabajo posterior). | Compila/verifica; ejecución con `LIOCAST_LOG=trace` probada |
| 18 | QA visual con DeskDive (estética, ruido ON/OFF, flujo <1 min, canvas 16:9/9:16 con widgets, honestidad de módulos); sin modificar código. | Evidencia en `qa-evidence/` (12 archivos, incl. `ui-qa.log` y capturas `case1`–`case5`). | Evidencia existente; fuera del repo |
| 19 | Corregir bugs visuales/funcionales: quitar `false ACTIVAS`, tarjetas `SALIDAS` sin truncar, UI en español, separar `[GRABAR]` de `[EMITIR]`; pestañas `ESCENAS/CAPAS/AGREGAR`; capas con orden Z/visibilidad/bloqueo; previews mock; barra inferior con mezclador+telemetría+log; modal `CFG`; mantener `verify`/`matrix`. | Cambios en `crates/ui-core` y `crates/ui` (render/interacción), `crates/app` (UI); commit `742e303` («native interactive studio UI», 12 archivos). | Verificado por `verify`/`matrix`; UI ejecutada en X11 |
| 20 | Diseñar e implementar `liucast-graph`: grafo DAG tipado (`VideoFrame`, `AudioPcm`, `WidgetOverlay`, `ControlSignal`), validación, subgrafos colapsables, serialización determinista; mapear captura/filtros/widgets/salidas; preset `local-mkv-1min`; tests y verify/matrix. | Nuevo crate `crates/graph` (22 tests); integración en `control`, `record-live`, UI y CLI (`graph`). Commit posterior a `742e303` en el árbol de trabajo (junto con `crates/video`, `crates/audio`, `crates/log`, `crates/ui-core`). | Compila/verifica; incluye preset y tests |
| 21 | Reemplazar PCM passthrough por encoding real **AAC-LC** y preparar **Opus** en `crates/codec`/`encoder`; tests de bitstream; validar con `ffprobe` un clip de 10 s (`record-live --audio-codec aac`); verify/matrix. | `crates/codec/src/aac.rs`, `aac_tables.rs`, fixtures `crates/codec/fixtures/aac_*.adts.hex`, `opus.rs`; `record-live --audio-codec aac|pcm`, `--audio-bitrate`; documentado en `HANDOFF_OPT.md` y README. | Implementación y tests presentes; `verify`/`matrix` PASS |
| 22 | Boceto ASCII de la vista de nodos y atajos de teclado para conectar/desconectar/agrupar/probar mocks. | Vista de nodos y atajos implementados en el renderer de `crates/ui` (`interaction.rs`, `native/mod.rs`), documentados en `ARCHITECTURE_SPEC.md` §1.10. | Implementado; verificado por tests |
| 23 | Crear `docs/ARCHITECTURE_SPEC.md` con grafo DAG, presupuestos, sync A/V, color/dithering, carga dinámica Linux/Windows, contratos FFI y matriz de protocolos/plataformas. | `docs/ARCHITECTURE_SPEC.md` (848 líneas, 5 secciones, §0–§5). | Archivo existente |
| 24 | Auditar el workspace contra `ARCHITECTURE_SPEC.md`: dependencias cruzadas no deseadas, 5 puntos de riesgo (copias extra/alloc hot-path/bloqueo), plan mínimo de traits para WHIP/SRT/audio comprimido/widgets sin tocar MKV. | Hallazgos incorporados a `HANDOFF_OPT.md` (§3–§4) y a los `TODO(opt-hw)` de `graph`/`control`/`audio`/`video`/`transport`. | Documentado; sin refactor masivo |
| 25 | Ampliar `crates/encoder/src/vaapi.rs` con HEVC/AV1 y `liucast vaapi-smoke --codec h264|hevc|av1` con detección real por render node y fallback; verify/matrix. | `vaapi.rs` con H.265/HEVC real y detección honesta de AV1 (según driver); subcomando `vaapi-smoke --codec`; estados `Verified`/`ProbeFailed`/`Unverified`. | Compila/verifica; host AMD con VA-API real |
| 26 | Audio: resampling dinámico con compensación de deriva (ALSA/PipeWire vs reloj monotónico), DSP (ganancia, soft limiter, noise gate, sidechain ducking), tests de 60 min simulados; verify/matrix. | Nuevo crate `crates/audio`: `resample.rs`, `dsp.rs`, `mixer.rs`, `ring.rs`, `pipeline.rs`; 25 tests; `// TODO(opt-hw)` de allocs/ring. | Tests presenti; verify PASS |
| 27 | Pipeline de vídeo: composición determinista 16:9+9:16 desde una fuente (crop, escalado bilineal/bicúbico, alpha premultiplicado), BT.709/BT.2020 rango limitado/completo, Bayer 4x4/8x8 + ruido ON/OFF, SIMD AVX2/SSE4.2/NEON con fallback y equivalencia bit a bit. | Nuevo crate `crates/video`: `color.rs`, `dither.rs`, `scale.rs`, `blend.rs`, `composite.rs`, `nv12.rs`, `simd/{mod,x86,neon}.rs`, `cubic_table.rs`; 64 tests; integrado en `record-live` (doble carril) y `stream`. | Tests + microbenchmarks documentados en `HANDOFF_OPT.md` §3 |
| 28 | Completar muxer fMP4 alineado a keyframes/IDR, tolerancia a cortes en MKV y fMP4 (flush incremental), tests de truncamiento con parser propio y `ffprobe`; verify/matrix. | `crates/container/src/fmp4.rs` con `flush_fragment()`, `parse_fmp4`; `crates/container/tests/ffprobe_tolerance.rs`; `crates/mkv/src/lib.rs` streaming sin seek y parser tolerante. | Tests y `ffprobe` documentados; verify PASS |
| 29 | Elevar SRT de contrato a transporte funcional o documentar subconjunto; implementar cliente WHIP (SDP offer/answer + HTTP sobre TLS 1.3 fail-closed); estados honestos. | `crates/transport/src/srt.rs` y `whip.rs` (framing/señalización/pruebas de protocolo; sin sesión multimedia completa), estados `Contract`/`Unavailable` conservados. | Contrato/pruebas; no sesión E2E |
| 30 | UI: corregir booleanos/texto truncado, unificar español, separar GRABAR/EMITIR; vista dual (modo rápido <1 min y modo nodos estilo Resolve) con reunión de capas, mini-mezclador, telemetría real, puertos tipados, cables ortogonales, subgrafos y preset `local-mkv-1min`; previews mock y modal `CFG`. | `crates/ui-core` (240+ líneas de estado/nodos/telemetría), `crates/ui` (render/interacción/nodos), `crates/app` UI; tests en `ui-core` y `ui`. | Compila/verifica; UI X11 ejecutada |
| 31 | Plataformas: Twitch chat real (IRC/EventSub sobre WSS/TLS 1.3) → bus de widgets; YouTube `liveChatMessages` con OAuth y backoff 403/429/5xx; TikTok honesto (`Contract`/`Unavailable`) con adaptador local/webhook. | `crates/platform/{twitch_chat.rs,youtube_chat.rs,tiktok_bridge.rs}`, `crates/net/ws.rs`; tests y estados explícitos; 30 tests en `platform`. | Implementación y tests; sin sesiones reales de chat |
| 32 | Paridad Windows x64/ARM64: raíces de certificados del sistema vía API nativa, backends WGC/DXGI y WASAPI con `cfg(target_os = "windows")`, documentar enlace de DLL Blood en host Windows. | `crates/net/src/tls/trust.rs` (crypt32), `crates/capture/src/windows/{dxgi,wasapi,com,mod}.rs`, `crates/capture/src/wasapi_format.rs`, `blood/probe-win/`, `crates/xtask/src/windows_dll.rs`; compilado en matriz, sin ejecución nativa Windows. | Cross-compila y pasa clippy; runtime no ejecutado |
| 33 | Estabilidad prolongada (Linux x64, 16:9+9:16 con `record-live` y UI `MOCK`), fuzzing básico de MKV/fMP4/RTMP/TLS, actualizar README/`HANDOFF_OPT.md` y changelog para `v0.2.0` con `xtask package` y workflow. | `CHANGELOG.md` (`0.2.0`), `README.md`, `HANDOFF_OPT.md`, `crates/xtask/src/package.rs`, `.github/workflows/release.yml`; fuzz en `mkv`, `container`, `rtmp`, `net::tls::fuzz`; tests de estabilidad en `record_live.rs`; `dist/` 0.2.0. | `verify`/`matrix` PASS; artefactos y release `v0.2.0` publicados en la fase 40 |
| 34 | Pulir `liucast-graph`: puertos fuertemente tipados con conversiones explícitas, rechazo de ciclos, subgrafos compuestos, puertos opcionales/fallback y estados `Live`/`Contract`/`Unavailable`; verify/matrix. | `crates/graph/src/lib.rs` (22 tests): `Payload`, conversiones RGBA↔BGRA, RGBA/BGRA→NV12, PCM→MixBus, MixBus→PCM16, feedback solo para `ControlSignal`, `compile_with_availability`, `BranchPlan`, `NodeAvailability` con cascada. | Tests + verify PASS |
| 35 | Compilar DAG a plan de ejecución por rama con bypass `[B]`, mute/solo `[M]`/`[S]`, caché de último frame/segmento por nodo; conectar a `DropOldest`+resync keyframe/IDR y `TODO(opt-hw)` DMA-BUF/SIMD; métricas por nodo. | `GraphRunner` con `begin_frame`, `should_evaluate`, `note_evaluated`, `note_drop`, `metrics`; `BranchDropPolicy::DropOldestResyncKeyframe`; integración en `control`/`record_live`; tests. | Implementado; verify PASS |
| 36 | Interacción UI tipo Resolve+OBS: selección múltiple, caja de recorte, desconexión rápida Alt/Shift+clic, alineación a grilla, paleta de nodos por categoría, miniaturas, inspector contextual, doble modo RÁPIDO/NODOS y preset `local-mkv-1min`. | `crates/ui/src/native/{mod,interaction}.rs`, `crates/ui-core/src/modules/*` y estado de nodos/inspector; tests de UI/UI-core. | Compila/verifica; UI ejecutada en X11 |
| 37 | **Fiabilidad de producción del sistema de nodos**: hot-swap atómico del grafo (cambiar filtros/widgets/cables sin reiniciar la grabación ni perder sync A/V); serialización determinista `.lcg`/JSON canónico con versiones y presets (`16:9-twitch`, `dual-16x9-9x16`, `local-mkv-1min`); tests de caos (desconexión en caliente, ciclos inválidos, cambio de resolución, caída de sink); verify/matrix. | `crates/graph/src/lib.rs`: `LCG_HEADER = "LIUCAST-GRAPH"`, `LCG_VERSION = 2`, `PRESETS`, `Graph::preset`, `to_lcg`/`from_lcg`, `GraphRunner::new_carrying`; `crates/control/src/lib.rs`: `hot_swap_graph`, `apply_graph_edit`, toggles atómicos; `crates/ui-core`: `ApplyGraphPresetByName`, `graph_presets`; `crates/app`: subcomando `liucast graph`, `record-live --graph PATH`; docs/CHANGELOG/HANDOFF actualizados; 9 tests nuevos. | **Verificado en esta sesión**: `xtask verify` PASS y `xtask matrix` 4/4 PASS |
| 38 | «corre la versión linux déjame ver cómo va» | Compilación (`cargo build -p liucast-app --bin liucast`), ejecución de `./target/debug/liucast ui --mock` con `LIOCAST_LOG=trace LIOCAST_LOG_FILE=target/ui-run.log`; ventana X11 mapeada; captura con `spectacle`; proceso estable sin ERROR/WARN. | **Verificado en esta sesión** (ver §3) |
| 39 | «haz un `.md` con todos los prompts corridos en general y cambios» | `BITACORA_PROMPTS_Y_CAMBIOS.md` (este documento), en la raíz de `liucast/`. | Generado |
| 40 | «haz push a github al main todo en main. y actualiza todo todo tambien el .md etc» | Consolidación de fases 20–39 en un commit sobre `main`; `web/` actualizada a `0.2.0` (HTML, `app.js`, `package.json`, tests); `CHANGELOG.md` con `0.2.0` sin `Unreleased`; `HANDOFF_OPT.md`, `PROJECT_CONTEXT_AND_PROMPTS.md` y esta bitácora movidos a la raíz de `liucast/` y actualizados; tag `v0.2.0` empujado → workflow `release.yml` (verify + matrix + package + `gh release create`) y redeploy de Vercel desde `main`. | `xtask verify` PASS, `xtask matrix` 4/4 PASS, `bun test` 30/30 PASS |
| 41 | Continuar el arreglo del CI de la release `v0.2.0` (run `52460458714` falló en “Run host verification”): los tests de `graph`/`control` asumían portal/ALSA reales del host. | `crates/graph/src/lib.rs`: nuevo oráculo determinista `nominal_availability(kind)` (contrato de plataforma, sin sondear filesystem/portal) y `Graph::port_statuses_with_availability`; los tests que dependían del host usan `plan_with_availability`/`compile_with_availability`/`port_statuses_with_availability` con ese oráculo (el comportamiento de producción sigue usando `node_availability`). `crates/control/src/lib.rs`: `StudioController` guarda el oráculo con el que compila los planes (`with_availability` para tests/preview offline; `new` sigue usando `node_availability`) y `hot_swap_graph` lo reutiliza. `crates/app/tests/reconnect_mkv.rs`: el sink de prueba registra el `Instant` antes de publicar el contador de intentos (corrige una carrera que hacía intermitente `destination_drop_reconnects…`). | **Verificado en esta sesión**, incluido el entorno CI simulado (`env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS -u XDG_RUNTIME_DIR -u DISPLAY`): `cargo test --workspace -- --test-threads=1` PASS, `xtask verify` PASS, `xtask matrix` 4/4 PASS, `bun test` 30/30 PASS |
| 42 | Viewport adaptable 1280x720+ con grilla nítida (headless y fallback X11/Win32 intactos), separar `[GRABAR]` de `[EMITIR]`; monitor dual `PREVIA/PROGRAMA 16:9` + visor `9:16` con zonas seguras alimentado por el último frame real del pipeline (`GraphRunner::cache`) o mock etiquetado; thumbnails cacheados por nodo con `// TODO(opt-hw)` (zero-copy/DMA-BUF/dirty-rect); mantener `LIOCAST_LOG` + panic hook y tests de resize, 16:9/9:16, caché de miniaturas y estados `Live`/`Contract`/`Unavailable` en `ui-core` y `ui`. | `crates/ui/src/native/mod.rs`: `WIDE_WIDTH=1280`/`WIDE_HEIGHT=720`, `MIN_*` 960x540, `MAX_*` 3840x2160, `Layout`/`layout_for`/`render_ui_sized` (compacto 960x540 = coordenadas históricas exactas), `draw_rapido_center` con monitor 16:9 + visor 9:16 (~30 %) que solo publica `Widget`/`Grip` para el visor editable, `draw_preview_monitor` (`Real` blit nearest / `Mock` patrón dither / `None` `SIN SENAL`), `draw_preview_badge`, `paint_monitor` + nueva `paint_canvas_safe_area` (**bug corregido:** antes `paint_canvas_frame` se dibujaba después del preview y lo borraba), `draw_node_thumbnail(..., cached)` con blit puro sin outline si hay caché; `native/x11.rs`: ventana 1280x720, `PMinSize` 960x540, `ConfigureEvent`/`CONFIGURE_NOTIFY` → `resize()` con imagen nueva y `XDestroyImage` vieja; `native/win32.rs`: `WM_SIZE` → `RawInput::Resize` y campos 1280x720; `native/interaction.rs`: `clamp_window` con `hitmap.window` y `request_redraw` cfg linux/windows. `crates/ui-core/src/lib.rs`: `PreviewSource::{None,Mock,Real}`, `PreviewSlot`, `PreviewState`, `CANVAS_LANDSCAPE/PORTRAIT`, `PREVIEW_MAX_*`, `UiCore::{set_preview_frame, clear_preview, preview, set_node_thumbnail, node_thumbnail}` (valida lienzo/tamaño/len, ignora `seq <=` si el actual es `Real`, swap de buffers); `can_emit()` deja de depender de `recording`. `crates/ui/src/lib.rs`: `UiSnapshot` expone `preview` y `node_thumbnails`. `crates/graph/src/lib.rs`: `NodeThumbnail{seq,width,height,pixels}` (máx 12x10, `new()->Option`, `pixel_at()->Option`), `GraphRunner::{record_thumbnail, thumbnail, thumbnails}`, `new_carrying` conserva thumbnails de nodos supervivientes. `crates/control/src/lib.rs`: reexport `NodeThumbnail` y `StudioController::{record_node_thumbnail, graph_thumbnails}`. `crates/app/src/record_live.rs`: `PreviewSink` con `publish_frame` (downscale nearest `downscale_frame_to_rgb` para `Rgba8`/`Bgra8`/`Nv12`/`Yuv420p` a 160x90 / 90x160, throttle 500 ms, swap de buffers), `publish_audio` (barras en nodo 2), `take_latest() -> PreviewUpdate`, `RecordLiveHandle::preview()`; `run_pipeline` conserva firma vía `run_pipeline_with_preview`. `crates/app/src/main.rs`: `UiRecording` guarda `preview`, `poll()` drena cada ~100 ms y aplica `set_preview_frame`/`set_node_thumbnail`, limpia con `clear_preview` al terminar. Tests nuevos (5 en `ui`, 2 en `record_live`) y corrección de lints `needless_late_init`, `manual_contains`, `chunks_exact_to_as_chunks`. | **Verificado en esta sesión**: `xtask verify` PASS, `xtask matrix` 4/4 PASS (-D warnings), CI simulada 526 passed / 0 failed / 11 ignored; `cargo fmt --all -- --check` clean |
| 42 | Viewport adaptable 1280x720+ con grilla nítida (headless y fallback X11/Win32 intactos), separar `[GRABAR]` de `[EMITIR]`; monitor dual `PREVIA/PROGRAMA 16:9` + visor `9:16` con zonas seguras alimentado por el último frame real del pipeline (`GraphRunner::cache`) o mock etiquetado; thumbnails cacheados por nodo con `// TODO(opt-hw)` (zero-copy/DMA-BUF/dirty-rect); mantener `LIOCAST_LOG` + panic hook y tests de resize, 16:9/9:16, caché de miniaturas y estados `Live`/`Contract`/`Unavailable` en `ui-core` y `ui`. | `crates/ui/src/native/mod.rs`: `WIDE_WIDTH=1280`/`WIDE_HEIGHT=720`, `MIN_*` 960x540, `MAX_*` 3840x2160, `Layout`/`layout_for`/`render_ui_sized` (compacto 960x540 = coordenadas históricas exactas), `draw_rapido_center` con monitor 16:9 + visor 9:16 (~30 %) que solo publica `Widget`/`Grip` para el visor editable, `draw_preview_monitor` (`Real` blit nearest / `Mock` patrón dither / `None` `SIN SENAL`), `draw_preview_badge`, `paint_monitor` + nueva `paint_canvas_safe_area` (**bug corregido:** antes `paint_canvas_frame` se dibujaba después del preview y lo borraba), `draw_node_thumbnail(..., cached)` con blit puro sin outline si hay caché; `native/x11.rs`: ventana 1280x720, `PMinSize` 960x540, `ConfigureEvent`/`CONFIGURE_NOTIFY` → `resize()` con imagen nueva y `XDestroyImage` vieja; `native/win32.rs`: `WM_SIZE` → `RawInput::Resize` y campos 1280x720; `native/interaction.rs`: `clamp_window` con `hitmap.window` y `request_redraw` cfg linux/windows. `crates/ui-core/src/lib.rs`: `PreviewSource::{None,Mock,Real}`, `PreviewSlot`, `PreviewState`, `CANVAS_LANDSCAPE/PORTRAIT`, `PREVIEW_MAX_*`, `UiCore::{set_preview_frame, clear_preview, preview, set_node_thumbnail, node_thumbnail}` (valida lienzo/tamaño/len, ignora `seq <=` si el actual es `Real`, swap de buffers); `can_emit()` deja de depender de `recording`. `crates/ui/src/lib.rs`: `UiSnapshot` expone `preview` y `node_thumbnails`. `crates/graph/src/lib.rs`: `NodeThumbnail{seq,width,height,pixels}` (máx 12x10, `new()->Option`, `pixel_at()->Option`), `GraphRunner::{record_thumbnail, thumbnail, thumbnails}`, `new_carrying` conserva thumbnails de nodos supervivientes. `crates/control/src/lib.rs`: reexport `NodeThumbnail` y `StudioController::{record_node_thumbnail, graph_thumbnails}`. `crates/app/src/record_live.rs`: `PreviewSink` con `publish_frame` (downscale nearest `downscale_frame_to_rgb` para `Rgba8`/`Bgra8`/`Nv12`/`Yuv420p` a 160x90 / 90x160, throttle 500 ms, swap de buffers), `publish_audio` (barras en nodo 2), `take_latest() -> PreviewUpdate`, `RecordLiveHandle::preview()`; `run_pipeline` conserva firma vía `run_pipeline_with_preview`. `crates/app/src/main.rs`: `UiRecording` guarda `preview`, `poll()` drena cada ~100 ms y aplica `set_preview_frame`/`set_node_thumbnail`, limpia con `clear_preview` al terminar. Tests nuevos (5 en `ui`, 2 en `record_live`) y corrección de lints `needless_late_init`, `manual_contains`, `chunks_exact_to_as_chunks`. | **Verificado en esta sesión**: `xtask verify` PASS, `xtask matrix` 4/4 PASS (-D warnings), CI simulada 526 passed / 0 failed / 11 ignored; `cargo fmt --all -- --check` clean |
| 43 | Panel izquierdo modular (`ESCENAS` CRUD, `CAPAS` con orden Z/`[O]`/`[L]` y vínculo capa↔nodo, `AGREGAR` con entradas de video/audio, filtros y widgets) e inspector contextual por tipo de nodo con controles reales (video, audio, filtros COLOR/TRAMA, widgets, salidas MKV/TWITCH/YOUTUBE/TIKTOK/RTMP/SRT), cero placeholders, aplicando cada edición por `StudioController::hot_swap_graph`/`apply_graph_edit` con rollback. | `crates/ui-core/src/lib.rs` (42 tests): `NodeParams::{value_for,set_value,step_control,toggle_control,cycle_control}` con clamps, labels públicos `format_label/scale_label/colorspace_label/range_label/bayer_label/color_label/codec_label`, `InspectorControl::{kind,step,param_key,label_es}`, `inspector_rows(kind)` (filas completas por tipo), `NodeInspector.{kind,rows}`, `UiCore::{commit_node_param,node_param_step,node_param_toggle,node_param_cycle,node_param_text_focus,node_param_trigger,create_scene,duplicate_scene,begin_rename_scene,scene_rename_char,scene_rename_backspace,scene_rename_commit,link_layer_node,unlink_layer_node}`, `UiCoreEvent::{CreateScene,DuplicateScene,BeginRenameScene,SceneRenameChar,SceneRenameBackspace,SceneRenameCommit,NodeParamStep,NodeParamToggle,NodeParamCycle,NodeParamTextFocus,NodeParamTrigger,LinkLayerNode,UnlinkLayerNode}`, snapshot `scene_rename`/`inspector_focus_control`. `crates/ui/src/lib.rs`: espejo de eventos/campos en `UiEvent`/`UiSnapshot`. `crates/ui/src/native/mod.rs`: `UiHit::{InspectorRow(control,action),AddNode,SceneAdd,SceneDup,SceneRename,LayerLink}`, `InspectorRowAction`, `NODE_PALETTE` (16 nodos), paleta compacta 2 columnas + rejilla `NODOS:` en wide/compacto, `[+]`/`[D]`/`[R]` en ESCENAS con campo de renombrado, botón `N` en CAPAS, `draw_node_inspector` pinta `inspector.rows` completas (Step/Toggle/Cycle/Text/Trigger) con valores reales en español. `crates/ui/src/native/interaction.rs`: `Key::Enter`, `scene_renaming` + `sync_flags` de 3 args, brazos de todos los hits nuevos. `crates/ui/src/native/{x11,win32}.rs`: `sync_flags(..., scene_rename.is_some())`. `crates/app/src/main.rs`: `apply_ui_event` con los 13 eventos nuevos. Tests: `ui-core` 7 nuevos, `ui` 5 nuevos + `dump_ui_bmps_for_visual_review` (`#[ignore]`, BMPs en `/tmp`), `interaction` 1 nuevo (`scene_renaming_owns_characters_and_enter_commits`). Lints corregidos: `needless_return`, `unnecessary_get_then_check`. | **Verificado en esta sesión**: `xtask verify` PASS, `xtask matrix` 4/4 PASS (-D warnings), CI simulada 546 passed / 0 failed / 12 ignored; `liucast-ui` 51 passed + 1 ignored, `liucast-ui-core` 42 passed, `liucast-app` 35 passed + 1 ignored |
| 44 | Grafo de nodos robusto (puertos tipados, conectores, subgrafos colapsables, `[B][M][S]`, selección múltiple/marquee/desconexión rápida/búsqueda por categoría, todo en español, sin booleano crudo ni texto truncado) + mezclador inferior con vúmetros `MIC`/`SISTEMA`/`MASTER` (`[MUTE]`/`[SOLO]`/ganancia) y telemetría `CPU`/`GPU`/`ENC`/`FPS`/`DROPS`/`BITRATE`/`RSS`/`VRAM` + QA visual y estabilidad. | `crates/sys/src/lib.rs`: `rss_kb()`, `vram_used_total_bytes()` (Linux; `None` en otros objetivos) con `// TODO(opt-hw)`. `crates/ui-core/src/lib.rs`: `AudioChannel::{Mic,System,Master}` (`label_es`), `RecordingMetrics{fps,bytes_written,packets_dropped,bitrate_bps,encoder}` (`is_active`), `UiCoreEvent::{ToggleSolo,ChannelGainDelta}`, `UiCore::{set_solo,toggle_solo,adjust_gain,set_audio_level,set_system_telemetry,set_recording_metrics,clear_recording_metrics}`; snapshot con `master_muted/master_solo/master_gain_db/master_level/rss_kb/vram_used_bytes/vram_total_bytes/recording_metrics`; `StartRecording` resetea métricas y `report_recording_end` las limpia. `crates/ui/src/lib.rs`: `UiSnapshot.{recording_metrics}`. `crates/ui/src/native/mod.rs`: mezclador de 3 filas con 8 segmentos por nivel real, `[MUTE]`/`[SOLO]`/`-/+` (`UiHit::{MuteMaster,Solo,GainDown,GainUp}`), `telemetry_memory_line()` (`RSS`/`VRAM`), `telemetry_line()` con métricas locales si `recording && local.is_active()`, `wrap_words()` (3 líneas sin cortar palabras) + `MODULE_H=60`, `node_type_label_es()`. `crates/ui/src/native/interaction.rs`: brazos de los hits nuevos. `crates/app/src/main.rs`: `sample_system_telemetry` a 1 Hz, `hardware_status` con `vendor:device`, `apply_ui_event` con `ToggleSolo`/`ChannelGainDelta`, `UiRecording::poll` aplica `set_recording_metrics`/`clear_recording_metrics`. `crates/app/src/record_live.rs`: `PreviewSink::{record_encoded_frame,frames_encoded,set_encoder,publish_live_metrics}`, `PreviewUpdate.metrics`, muestreo a 1 Hz (fps, bytes, bitrate delta, `packets_dropped`), `system_peak_bits` con `// TODO(opt-hw)`, cancelación conserva MKV usable (`grabacion guardada: … | aviso: …`). `crates/capture/src/{linux,windows}/*`: throttle de avisos de cola llena (1.º y cada 120). `crates/transport/src/lib.rs` y `crates/ui-core/src/modules/*`: textos en español. Tests nuevos (9): `recording_metrics_publish_live_samples_and_clear_on_stop`, `master_bus_derives_level_and_solo_and_gain_clamp`, `system_telemetry_stores_rss_and_vram_samples` (`ui-core`), `rss_and_vram_samples_are_sane_when_available` (`sys`), `mixer_meters_reflect_real_levels_and_telemetry_reports_memory`, `telemetry_line_uses_live_local_metrics_while_recording`, `module_detail_wraps_at_word_boundaries_without_cutting_words` (`ui`), `preview_sink_exposes_mic_peak_even_when_thumbnail_is_throttled`, `preview_sink_publishes_live_recording_metrics_with_encoder_label` (`app`). | **Verificado en esta sesión**: `cargo fmt --all -- --check` clean; `xtask verify` PASS; `xtask matrix` 4/4 PASS (-D warnings); CI simulada 555 passed / 0 failed / 12 ignored; QA real X11 con OCR (`FPS 2 | DROPS 0 | BITRATE 1639 KBPS | SALIDAS ... ACTIVAS`), MKV conservado al cancelar (3.9 MB, `ffprobe` H.264 2560x1440 + AAC) y throttle confirmado (4 avisos en ~12 s vs ~411). Límites: `SISTEMA` en `0.0` honesto hasta captura del monitor sink; build debug a 2560x1440 no alcanza tiempo real |
| 45 | Autorización explícita `Live`: formatos `BGRA8`/`RGBA8`/`BGRX8`/`RGBX8`, `NV12` y `P010` (10-bit); `BT.709`/`BT.2020` limitado/completo, transferencias `SDR`/`PQ`/`HLG` etiquetadas; LUT 1D/3D `.cube` (parser, tetraédrica/trilinear, intensidad, bypass, Log/Rec709, orden antes/después de TRAMA/RUIDO, caché); `CHROMA_KEY`/luma key (hex, similarity/smoothness, spill, luma preserve, clip black/white, `MASK_VIEW`, garbage matte, alpha premultiplicado); controles en el inspector (`FORMAT/COLOR`, `LUT`, `CHROMA_KEY`) y tests de equivalencia; `xtask verify`/`matrix` 4/4. | `crates/video/src/lut.rs` (`parse_cube`, `Lut`, `LutSpace::{Log,Rec709}`, `apply_lut_frame`, `apply_lut_frame_with_effects`, `apply_effects_plane_frame`, `LutCache`), `crates/video/src/key.rs` (`ChromaKeyConfig`, `LumaKeyConfig`, `parse_hex_color`, `apply_chroma_key`, `premultiply_keyed_frame`, `solid_frame`), `crates/video/src/pixel.rs` (`expand_padding_byte`, `rgba_to_p010`, `p010_to_nv12`), `crates/video/src/color.rs` (`ColorInfo::new`/`with_transfer`, `ColorSpace`, `TransferFunction`, `coefficients()`), `crates/video/src/nv12.rs` (`rgba_to_nv12` con `PixelEffects`), `crates/video/src/blend.rs` (mismo formato 4-byte), `crates/codec/src/color.rs` (`VideoColorInfo`, `BT709_LIMITED`/`BT2020_PQ_LIMITED`/`BT2020_HLG_LIMITED`) + `h264_config_with_color`/`h265_config_with_color`/`av1_config_with_color`, `PixelFormat::{Rgba8,Bgra8,Bgrx8,Rgbx8,Nv12,Yuv420p,P010}`, `crates/encoder/src/vaapi.rs` (`EncoderSettings.effects`, `frame_to_nv12_with_color`), `crates/capture/src/{linux/pod,linux/drm,windows/dxgi}.rs` (BGRX/RGBX), `crates/graph/src/lib.rs` (`FilterKind::{Lut,ChromaKey}`, `GraphNode::{param,set_param,remove_param}`, `Graph::{node_param,set_node_param}`), `crates/ui-core/src/lib.rs` (`NodeParams` con `colorspace,range,bayer,noise,noise_intensity,transfer,lut_file,lut_intensity,lut_space_in,lut_space_out,lut_order,lut_tetrahedral,lut_compare,key_color,key_similarity,key_smoothness,key_spill,key_luma_preserve,key_clip_black,key_clip_white,key_mask_view,luma_key,luma_threshold`, `ChromeState`, filas del inspector), `crates/ui/src/native/mod.rs` (`NODE_PALETTE` con LUT/KEY, `inspector_row_value`), `crates/app/src/record_live.rs` (`RecordLiveOptions` + flags `--lut*`, `--chroma-key`, `--key-*`, `--luma-key`, `--luma-threshold`, `--transfer`, `--colorspace`, `--range`, `--dither`, `--noise`, `--bayer`; `LutStage`/`FilterChain` con `build`, `is_active`, `key_active`, `encoder_effects`, `apply`, `flatten_keyed`; `video_worker` con cadena), `crates/app/src/main.rs` (`print_help`, `recording_filter_arguments` en Linux). Tests nuevos: 7 en `record_live` y 1 en `main` además de los de `video`/`codec`/`ui-core`. | **Verificado en esta sesión**: `cargo fmt --all -- --check` clean; `xtask verify` PASS; `xtask matrix` 4/4 PASS (`-D warnings`); CI simulada 603 passed / 0 failed / 12 ignored; prueba release real 16:9 con `.cube` identidad + `--chroma-key green --transfer pq --colorspace bt2020 --range completo --dither si --noise si --bayer 8x8 --lut-order despues` → drift -39 ms, 91 paquetes, `ffprobe` `h264 640x360 yuvj420p color_range=pc color_space=bt2020nc color_transfer=smpte2084` + `aac 48000/2`, `ffmpeg -f null -` exit 0; prueba dual 16:9+9:16 con luma key → 231330 + 192164 bytes, drift -9 ms. Límites: 10-bit real en VA-API `Unsupported`; HDR solo etiquetado; `NoiseConfig` sin intensidad en `record-live`; garbage matte/`luma_key.invert`/`lut_compare` no expuestos en parser/UI; build debug con filtros cae a ~5 fps |

### Prompts de continuación repetidos

Los mensajes `continue`, `acontinue`, `continua` y `apruebo` se emitieron en
numerosas iteraciones entre las fases 16–37. Se contabilizan como continuaciones
operativas de la fase inmediatamente anterior; no introdujeron requisitos nuevos
y se agruparon por fase en la tabla.

---

## 2. Cambios por módulo (inventario acumulado)

| Ruta / crate | Lenguaje | Responsabilidad y cambios relevantes |
|---|---|---|
| `crates/core` | Rust | Dominio `no_std`: escenas, fuentes, geometría, destinos. |
| `crates/encoding` | Rust | Binario, LEB128, Base64, URL y JSON internos. |
| `crates/codec` | Rust | Headers/bitstream H.264/H.265/AV1/VP9, AAC-LC (`aac.rs`, `aac_tables.rs`, fixtures), Opus (`opus.rs`), FLAC/PCM, PTS/DTS; `color.rs` (`VideoColorInfo`, BT.709/BT.2020 limitado/completo, PQ/HLG); 35 tests. |
| `crates/encoder` | Rust | Registro/negociación/fallback; VA-API H.264/H.265/AV1 en `vaapi.rs`; software RAW/PCM. |
| `crates/capture` | Rust | Linux: portal+PipeWire, PipeWire directo, DRM/KMS, ALSA (`linux/*.rs`). Windows: DXGI Desktop Duplication, WASAPI, COM, `wasapi_format.rs` (`windows/*.rs`). |
| `crates/audio` | Rust | Resampler con compensación de deriva, DSP (ganancia, soft limiter, noise gate, sidechain ducking), mixer, ring buffer, pipeline; 25 tests. |
| `crates/container` | Rust | Trait `Muxer`, FLV, fMP4 fragmentado con `flush_fragment`, adaptador MKV; tests `ffprobe_tolerance.rs`. |
| `crates/graph` | Rust | DAG tipado, conversiones explícitas, subgrafos, availability/fallback, `BranchPlan`/`Branch`, `GraphRunner`, presets, `.lcg` v2, `new_carrying`, thumbnails cacheados por nodo, `FilterKind::{Lut,ChromaKey}` y `Graph::{node_param,set_node_param}`; 29 tests. |
| `crates/log` | Rust | `LIOCAST_LOG`/`LIOCAST_LOG_FILE`, timestamp monotónico, hilo/módulo, panic hook con flush. |
| `crates/mkv` | Rust | Muxer/parser EBML/Matroska, streaming tolerante a cortes, fuzz de entradas malformadas. |
| `crates/stream` | Rust | Multistreaming, doble lienzo, colas acotadas, `DropOldest` + resync por keyframe, `DropCounters`, reconexión/backoff, métricas. |
| `crates/video` | Rust | Color BT.709/BT.2020 limitado/completo + transferencia SDR/PQ/HLG, Bayer 4x4/8x8 + ruido, LUT 1D/3D `.cube` (`lut.rs`, tetraédrica/trilinear, intensidad, `LutCache`), chroma/luma key + spill + `premultiply_keyed_frame` (`key.rs`), `expand_padding_byte`/`rgba_to_p010`/`p010_to_nv12` (`pixel.rs`), alpha premultiplicado, crop/scale bilineal/bicúbico, NV12 con `PixelEffects`, SIMD AVX2/SSE4.1/NEON + fallback, composición 16:9+9:16; 92 tests. |
| `crates/transport` | Rust | RTMP/RTMPS (TLS), SRT (`srt.rs`), WHIP (`whip.rs`); estados `Live`/`Contract`/`Unavailable`. |
| `crates/auth` | Rust | OAuth/PKCE/state/loopback, SHA-256, `SystemOAuthClient`, tokens en llavero. |
| `crates/control` | Rust | Perfiles, escenas, salidas, encoder, telemetría, perfiles HW; `hot_swap_graph`/`apply_graph_edit`/toggles atómicos con rollback; `record_node_thumbnail`/`graph_thumbnails`. |
| `crates/media` | Rust | Recorder sintético y `PacketRecorder` MKV/FLV/fMP4. |
| `crates/hw-probe` | Rust | Enumeración PCI/GPU/VRAM/PCIe, caché, perfiles recomendados y smoke real por perfil (`Verified`/`ProbeFailed`/`Unverified`). |
| `crates/platform` | Rust | Twitch/YouTube/TikTok/RTMP/RTMPS, validación/plan offline; `twitch_chat.rs`, `youtube_chat.rs`, `tiktok_bridge.rs`. |
| `crates/widget` | Rust | Layouts JSON, snap/drag/resize, bus de eventos acotado, mock offline. |
| `crates/replay` | Rust | Ring buffer de paquetes, alineación a keyframes, exportación de clips. |
| `crates/hal` | Rust | Contratos OS/arch y sustitutos deterministas (`cfg` para Linux/Windows y arquitecturas). |
| `crates/sys` | Rust | Reloj, rutas, entorno, CPU/GPU del sistema. |
| `crates/secrets` | Rust | Keyring Linux y Credential Manager Windows (compilado, sin runtime Windows). |
| `crates/net` | Rust | TCP, transporte en memoria, TLS 1.3 fail-closed (X25519/AES-128-GCM/SHA-256/X.509/roots del sistema), WebSocket (`ws.rs`), fuzz TLS. |
| `crates/rtmp` | Rust | URL, AMF0, chunks y cliente RTMP/RTMPS (handshake/connect/publish/FLV sink). |
| `crates/blood` | Rust | Runtime/ABI Blood↔Rust (`staticlib` Linux, loader dinámico DLL Windows). |
| `crates/ui-core` | Rust | Estado del estudio, snap 16:9/9:16, chrome conmutable, bus mock, módulos por plataforma, vista nodos/telemetría, presets; `PreviewState`/`PreviewSlot` y thumbnails por nodo (`set_preview_frame`/`set_node_thumbnail`); 34 tests. |
| `crates/ui` | Rust | Modelo/eventos, renderer software retro adaptable 960x540–3840x2160 (base wide 1280x720, biseles, dithering, ruido), monitor dual 16:9+9:16 con preview real/mock, interacción puntero/teclado, vista de nodos, backend headless y ventanas X11/Win32 con resize; 45 tests. |
| `crates/app` | Rust | CLI: `probe`, `record`, `record-live` (con `PreviewSink` hacia la UI), `preflight`, `vaapi-smoke`, `graph`, `ui`, `auth`, `widget`, `replay`, `self-test`; 37 tests + integración. |
| `crates/xtask` | Rust | `verify`, `matrix` (4 targets), `package`, `windows-dll`; 12 tests. |
| `blood/core`, `blood/probe`, `blood/probe-win` | Blood 0.0.23 | Reglas puras, sonda ABI/callbacks/hilos/traps y variante Windows sin callbacks importados. |
| `web/` | HTML/CSS/JS estático | Sitio promocional retro (no es parte del binario), `vercel.json` (`outputDirectory: "web"`), tests con Bun (`web/test/*.test.js`). |
| `docs/` | Markdown/SVG | `ARCHITECTURE_SPEC.md`, `blood-rust-boundary.md`, `phase1.md`–`phase3.md`, `banner.svg`, `badges.svg`. |
| `.github/workflows/release.yml` | YAML | CI de release en tags `v*`: instala Blood 0.0.23, rustfmt/clippy/targets/cargo-xwin, ejecuta verify/matrix/package, verifica sumas y crea/actualiza el release. |
| `dist/` | binarios | Artefactos `0.1.1` y `0.2.0` (`.deb` amd64/arm64, `.exe` Windows x64/arm64) y `SHA256SUMS.txt`; ignorados por git, se regeneran con `xtask package` y los sube el workflow en cada tag `v*`. |

---

## 3. Verificación ejecutada y comandos reproducibles

### 3.1 Esta sesión

```sh
cd "/home/marcy/Desktop/streamlabs linux blood/liucast"
export PATH="$HOME/.blood/bin:$PATH"
cargo fmt --all -- --check       # clean
cargo run -q -p xtask -- verify
# → verify: all checks passed
#   self-test: ok (2 tracks, 8 blocks, 20844 bytes)
#   blood/probe, blood/probe-win, blood/core: check/test/lint OK

cargo run -q -p xtask -- matrix
# → matrix: 4 of 4 targets checked; runtime tests only ran on the host target
#   (x86_64/aarch64 Linux y Windows MSVC; aviso esperado de DLL Blood omitida en Windows cross)

# Reproducción del entorno de CI (sin portal/ALSA/DRM; fase 41 y usada en la fase 45):
mkdir -p /tmp/empty-runtime
env -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS -u XDG_RUNTIME_DIR -u DISPLAY \
  XDG_RUNTIME_DIR=/tmp/empty-runtime cargo test --workspace -- --test-threads=1
# → 603 passed; 0 failed; 12 ignored

cargo test -p liucast-ui -p liucast-ui-core -p liucast-control -p liucast-graph --lib
# → 45 / 34 / 13 / 24 ok (fase 42); en fase 44: ui 55, ui-core 45, app 39
```

Prueba real release de la fase 45 (host Linux x64, build `--release`):

```sh
./target/release/liucast record-live --video-source synthetic --width 640 --height 360 \
  --audio-capture synthetic --duration-ms 3000 --lut /tmp/liucast-identidad.cube \
  --lut-intensity 80 --lut-order despues --chroma-key green --transfer pq \
  --colorspace bt2020 --range completo --dither si --noise si --bayer 8x8
# → ok, drift -39 ms, 91 paquetes de vídeo; filtros: color=ColorSpace{Bt2020,Full}/Pq
#   lut=true key=true luma=false dither=Some(S8) noise=true orden=DESPUES rgb_ok=true
# ffprobe: h264 640x360 yuvj420p color_range=pc color_space=bt2020nc color_transfer=smpte2084 + aac 48000/2
# ffmpeg -f null - → exit 0

./target/release/liucast record-live ... --dual-output /tmp/liucast-ported-916.mkv \
  --dual-width 180 --dual-height 320 --lut ... --chroma-key green --luma-key si \
  --luma-threshold 10 --lut-order antes --dither si --noise si --bayer 4x4
# → ok, 16:9 231330 bytes + 9:16 192164 bytes, drift -9 ms
```

QA real de la fase 44 (host Linux X11, 2560x1440, build debug):

```sh
LIOCAST_LOG=trace LIOCAST_LOG_FILE=target/ui-qa.log ./target/debug/liucast ui
# → ui: backend=X11; modules=[("twitch", Live), ("youtube", Live), ("tiktok", Contract), ("rtmp", Live), ("srt", Contract)]
# F5 inicia grabación real VA-API 2560x1440 H.264+AAC → MKV
# Telemetría leída por OCR (tesseract eng): FPS 2 | DROPS 0 | BITRATE 1639 KBPS | SALIDAS ... ACTIVAS
# F5 de nuevo → "grabacion guardada: /home/marcy/Videos/liucast-1798535894.mkv (3.9 MB) | aviso: ..."
# ffprobe: h264 2560x1440 + aac; throttle de cola llena: 4 avisos en ~12 s (antes ~411)
```

Fase 40 (para evidencia previa de la UI, no re-ejecutada en la fase 44):

```sh
cargo build -p liucast-app --bin liucast
LIOCAST_LOG=trace LIOCAST_LOG_FILE=target/ui-run.log RUST_BACKTRACE=1 \
  ./target/debug/liucast ui --mock
```

Salida relevante de la UI (fase 40):

```text
ui: backend=X11; modules=[("twitch", Live), ("youtube", Live), ("tiktok", Contract), ("rtmp", Live), ("srt", Contract)]
ui: layout=/home/marcy/.config/liucast/layout.json (...)
```

Log (`target/ui-run.log`) verificó en la fase 40:

- `libva.so.2` / `libva-drm.so.2` cargadas por `dlopen`; VA display sobre
  `/dev/dri/renderD128` con Mesa Gallium y AMD Radeon RX 6600M;
- sesiones H.264 (`1080x1920` y `1080x1080`) con `profile=H264High`,
  `fps=30`, bitrate y `keyframe_interval=60`;
- conversión `RGBA→NV12` con `backend=avx2`;
- `hw_probe`: `encoder_gpu=0000:03:00.0`, `composition_gpu=0000:e8:00.0`,
  2 perfiles y caché `~/.cache/liucast/hw-profile.json`;
- ventana X11 mapeada (`0xe00001`) con título
  `LiuCast | listo: pulsa GRABAR o F5 ... | MODO RAPIDO | RUIDO SI | TRAMA SI | MOCK SI`;
- sin líneas `ERROR` ni `WARN` en el log; proceso estable y RSS ~74 MB.

`grim` no pudo capturar (el compositor no expone protocolo screencopy);
`spectacle -b -n -f -o target/ui-capture.png` generó una captura 2560x1440.
La captura está en `liucast/target/ui-capture.png`.

Pendiente de la fase 42 (viewport + preview): no se ejecutó la UI gráfica en
esta sesión; la cobertura es la suite automática (`wide_layout_1280x720_*`,
`preview_monitor_blits_real_frame_and_labels_mock`,
`node_thumbnails_override_static_bitmap`,
`canvas_switch_16_9_and_9_16_updates_editable_monitor`,
`resize_keeps_hitmap_coherent`, `preview_sink_downscales_*`,
`preview_sink_publishes_audio_bars_*`).

### 3.2 Conteo de tests por crate (grep `#[test]`)

| Crate | Tests | Crate | Tests | Crate | Tests |
|---|---:|---|---:|---|---:|
| `video` | 92 | `net` | 64 | `ui` | 55 |
| `app` | 47 | `ui-core` | 46 | `codec` | 35 |
| `platform` | 30 | `encoder` | 30 | `graph` | 29 |
| `audio` | 25 | `rtmp` | 17 | `control` | 15 |
| `container` | 15 | `auth` | 13 | `xtask` | 12 |
| `capture` | 12 | `transport` | 10 | `stream` | 9 |
| `mkv` | 9 | `hw-probe` | 7 | `blood` | 7 |
| `widget` | 6 | `media` | 6 | `log` | 6 |
| `encoding` | 6 | `sys` | 5 | `core` | 4 |
| `replay` | 3 | `secrets` | 2 | `hal` | 2 |
| **Total** | **619** | | | | |

### 3.3 Conteo de `TODO(opt-hw)` y estado de git

- `grep -rn "TODO(opt-hw)" crates --include='*.rs'` → **85** marcadores en
  código fuente (antes 80).
- `HANDOFF_OPT.md` → referencias/marcadores priorizados actualizados con la
  fase 45 (LUT/key/pixel/`FilterChain`).
- `git log --oneline` → 22 commits en `main`; `HEAD` = `31e1a57`
  (`origin/main` previo al commit de cierre de la fase 45); las fases 42–45
  están en el árbol de trabajo hasta el commit de cierre.
- `git status --porcelain` → modificado durante la fase 45; vacío tras el
  commit de cierre.
- Tags locales/remotos: `v0.1.0` (`9345f9c`), `v0.1.1` (`5e9d657`) y `v0.2.0`
  (creado en la fase 40).
- `gh release view v0.2.0 -R AmeliaDi/liucast` → `LiuCast v0.2.0` con los
  cuatro paquetes `liucast_0.2.0_*.deb`/`.exe` y `SHA256SUMS.txt`, publicados
  por `.github/workflows/release.yml`.

### 3.4 Matriz de compilación

| Objetivo Rust | check + clippy `-D warnings` | Runtime |
|---|---|---|
| `x86_64-unknown-linux-gnu` | PASS | Tests, self-test, Blood y UI ejecutados en host |
| `aarch64-unknown-linux-gnu` | PASS | No ejecutado |
| `x86_64-pc-windows-msvc` | PASS (DLL Blood omitida en cross; loader dinámico compilado) | No ejecutado |
| `aarch64-pc-windows-msvc` | PASS (DLL Blood omitida en cross; loader dinámico compilado) | No ejecutado |

---

## 4. Límites honestos y deuda técnica abierta

1. **Consolidación en git (fase 45):** las fases 42–45 (viewport/preview, panel modular/inspector, mezclador/telemetría y LUT/key/color/`FilterChain`) quedan en el árbol de trabajo hasta el commit de cierre de la fase 45 sobre `main`; `HEAD` anterior = `origin/main` = `31e1a57`. El push se hace directo a `main` (sin PRs).
2. **Release `v0.2.0`:** tag `v0.2.0` empujado; el workflow
   `.github/workflows/release.yml` ejecuta verify/matrix/package y publica los
   cuatro artefactos y `SHA256SUMS.txt` con `gh release create`.
3. **Web:** Bun 1.5.0 instalado en el host; `bun test` pasa 30/30 en `web/`
   (incluida la regex de enlaces `releases/download/v0.2.0/`). El sitio es
   estático y `vercel.json` del repo apunta a `web/`; Vercel despliega desde
   `main` en el dominio `liucast.lol`. Existe además un repo separado
   `liucast-web/` con el commit `97b4972` y remoto
   `AmeliaDi/liucast-web.git`, que no es la copia activa del repo principal.
4. **Verificación sostenida:** `verify` y `matrix` pasan, pero no se ejecutó en
   esta sesión la prueba de 1 hora a 1080p60 ni captura real de escritorio con
   portal; el CHANGELOG registra 5 min sintéticos 720p30 con 0 drops y deriva
   -8 ms, y ~21.7 fps en 1080p dual por coste CPU de composición. Las cifras
   son del handoff/CHANGELOG, no remedidas aquí.
5. **Windows y ARM64:** solo `check` + `clippy` en cross; no hay ejecución
   nativa de TLS roots, DXGI/WASAPI, DLL Blood ni llavero Windows.
6. **Transportes:** RTMPS/SRT/WHIP tienen protocolo/señalización y tests, pero
   no sesiones multimedia reales contra un ingest; OAuth no se probó con
   credenciales reales; TikTok sigue `Contract`/`Unavailable`.
7. **Seguridad:** secretos en `String`/`[u8]` sin zeroización; TLS es subconjunto
   mínimo no auditado; no usar aún como garantía de producción.
8. **Rendimiento:** 85 `TODO(opt-hw)` pendientes (SIMD/AVX2/NEON, zero-copy
   DMA-BUF/D3D11, ring buffers SPSC, TLS con AES-NI/ARMv8, UI dirty-rect, RCU
   para hot-swap, MDCT AAC/Opus, downscale/blit del preview, caché de
   `rss_kb`/`vram_used_total_bytes` en `crates/sys`, captura del monitor sink
   para el nivel `SISTEMA` en `PreviewSink::system_peak_bits`, LUT/key/pixel
   10-bit escalares y `FilterChain::flatten_keyed` en el hilo de captura).
11. **Preview en vivo solo en Linux:** `PreviewSink` lo alimenta `record-live`
    desde el hilo de captura; en Windows el monitor wide pinta patrón `Mock` o
    `SIN SENAL` y no hay prueba de rendimiento del renderer wide a 1280x720+
    (sí tests de layout, hitmap, resize y blit).
9. **Secretos del workspace:** `.ok` en la carpeta padre
   (`/home/marcy/Desktop/streamlabs linux blood/.ok`) contiene token de Vercel y
   cadenas de base de datos; está fuera del repo git y **no se reproduce** en
   este documento.
10. **`legacy/`:** referenciado en docs históricas pero ausente del árbol; no
    forma parte del workspace activo ni de esta bitácora como código.
12. **Mezclador/telemetría (fase 44):** el nivel `SISTEMA` del mezclador
    permanece en `0.0` honesto hasta que exista captura del monitor sink
    (PipeWire/ALSA) o del loopback WASAPI; los vúmetros se refrescan a ~10 Hz
    y la telemetría a 1 Hz; en build debug a 2560x1440 la grabación rinde
    ~2–25 fps y supera el límite de deriva de 100 ms por coste CPU (usar
    `--release` para pruebas de grabación; `record-live` release mide
    30.02 fps con 61 ms). No hay test visual automatizado del mezclador: la
    evidencia es QA manual con OCR sobre captura X11.
13. **Filtros de vídeo (fase 45):** LUT/chroma key/luma key/color/dither/ruido
    se aplican en `record-live` y se editan en la UI, pero el motor de
    `liucast-graph` no ejecuta aún las conversiones (solo modela nodos y
    parámetros); el 10-bit `P010` no lo acepta VA-API y HDR es solo etiquetado
    (`--transfer pq|hlg`); el build debug a 640x360 con filtros cae a ~5 fps y
    puede superar el límite de deriva de 100 ms (usar `--release`);
    `Graph::set_node_param` limita los valores a 128 bytes (rutas LUT largas
    rechazadas); `NoiseConfig` no tiene intensidad en `record-live`;
    `lut_compare`, garbage matte y `luma_key.invert` no se exponen en parser/UI.

---

## 5. Índice rápido para una sesión nueva

1. Leer `PROJECT_CONTEXT_AND_PROMPTS.md` (§1–§3) para el estado por etiquetas y
   `HANDOFF_OPT.md` (§3–§4) para hot paths, deuda y mediciones.
2. Leer esta bitácora (§1–§2) para reconstruir la secuencia de prompts y qué
   tocó cada fase.
3. Verificar la base:

   ```sh
   cd "/home/marcy/Desktop/streamlabs linux blood/liucast"
   export PATH="$HOME/.blood/bin:$PATH"
   cargo run -q -p xtask -- verify
   cargo run -q -p xtask -- matrix
   ```

4. El árbol de trabajo activo es `hygiene/blood-030-conflicts`. Tras el
   commit de docs de esta purga, `git status --short` debe quedar vacío.
   Si hay cambios nuevos, revisar `git diff`, pasar `xtask verify` y
   `cargo test --workspace`, y crear un commit o tag solo con aprobación.
5. Para probar la UI en Linux local:

   ```sh
   cargo build -p liucast-app --bin liucast
   LIOCAST_LOG=trace LIOCAST_LOG_FILE=target/ui-run.log \
     RUST_BACKTRACE=1 ./target/debug/liucast ui --mock
   ```

   Atajos: `F5`/GRABAR, `F2` trama, `F3` ruido, `F4` mock, `Tab`/`F6`
   RÁPIDO/NODOS, `1`/`2` lienzo 16:9/9:16, `F1` guardar layout, `Esc` salir.
6. Referencias del repo: `docs/ARCHITECTURE_SPEC.md`, `docs/blood-rust-boundary.md`,
   `README.md`, `CHANGELOG.md`, `Cargo.toml`.

---

*Documento generado sin modificar código fuente, `xtask verify` ni
`xtask matrix`. No incluye secretos.*
