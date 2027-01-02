# LiuCast: diagnóstico y avance del estudio

Fecha de corte: 2027-01-01. Estado: **regresiones visuales del rebuild corregidas en `ui-integracion`; la UI no está aprobada**.

## Estado actual y siguientes pasos

- **`main` local.** Fast-forward a `ui-integracion` tras higiene.
  Incluye Blood 0.0.30 y el rebuild UI. Sin push: las reglas del
  proyecto lo prohíben. El checkout del usuario en `ui-nueva-casual`
  no se tocó. La aprobación visual sigue pendiente.
- **Integración UI.** Rama `ui-integracion` en
  `/home/marcy/Desktop/liucast test/wt-ui-integracion`. `liucast ui`
  arranca en tema oscuro, sin modal de primer uso. Studio Lite queda
  en `--studio-lite`. No se analizaron capturas.
- **Integración Blood.** Rama `integracion-blood` en
  `/home/marcy/Desktop/liucast test/wt-integracion-blood`.
- **Integración Blood.** Rama `integracion-blood` en
  `/home/marcy/Desktop/liucast test/wt-integracion-blood`.
- [Motor DAG](docs/phase1-dag-obs.md): planificación hasta ABI v43, kernels
  v44–v55 y lote v56–v59. Los llamadores de producción de conversión, FLV,
  reconexión y plan de escala siguen en Rust: el FFI por operación y el
  lote de 32 conversiones siguen más lentos que el cálculo local. Blood
  queda como oráculo verificado.
- [Widgets y salida](docs/phase3-native-widgets.md): perfiles reactivos,
  simulcast RTMPS probado en loopback autenticado y recuperación de GPU por
  fallo inyectado. Pendientes: emitir a proveedores reales, comprobar pérdida
  física de GPU y ejecutar en Windows ARM64.
- **50 % en Blood: pendiente.** En este corte: Rust 83.653, Blood 3.341,
  Assembly 0, Blood **3,840495 %**. Hacen falta 40.156 líneas no-Blood
  más. No se infló código para la cuota ni se retiró Rust de producción.
- En este corte: pin Blood **0.0.30**; `xtask verify` PASS; `xtask matrix`
  4/4 PASS. Runtime Windows/ARM64 sigue sin probar. EMITIR sigue
  deshabilitado. Sin dependencias C nuevas.

Las secciones numeradas conservan el historial, no el estado vigente.

## 32. Tema oscuro, primer uso opcional y etiquetas completas

2027-01-01. Worktree `/home/marcy/Desktop/liucast test/wt-ui-integracion`.
Blood 0.0.30. Sin push, sin `.ok`, sin secretos, sin emisión real, sin
analizar capturas y sin tocar el checkout sucio del usuario.

El estudio casual arranca en oscuro (`state[7]` bit 0) y sin modal
bloqueante. Ayuda/F1 abre una banda de primer uso en la barra de
estado, con Siguiente y Saltar. Las etiquetas Nueva, Duplicar,
Renombrar, Elige un nodo, SALIDA y Silencio caben a 1280×720; el
recorte vertical ya no corta el descendente de la `g`.

`cargo test --workspace` PASS. `liucast ui` se relanzó en X11
(`backend=X11`) a 1280×720. Captura guardada sin abrirla:

| Archivo | Bytes |
|---|---|
| `docs/capturas/fix-oscuro-x11-1280x720.bmp` | 2.764.854 |

**probado:** `cargo test --workspace`, ventana X11 1280×720, BMP
guardado.
**sin probar:** arrastre real, Win32, ARM64 runtime, aspecto de la
captura, Wayland en esta pasada.
**pendiente:** revisión humana. No se declara la UI aprobada.

## 31. Recaptura tras higiene de bloqueos UI

2027-01-01. Worktree `/home/marcy/Desktop/liucast test/wt-ui-integracion`.
Blood 0.0.30. Sin push, sin `.ok`, sin secretos, sin emisión real, sin
analizar capturas y sin tocar el checkout sucio del usuario.

Se recapturaron los BMP `rebuild-*` desde el framebuffer 1280×720
(`export_rebuild_ui_captures_without_opening`). `liucast ui --workspace
rebuild-walk --mock` imprimió `backend=Wayland`. La ventana se cerró
después. No se abrieron las capturas.

| Archivo | Bytes |
|---|---|
| `docs/capturas/rebuild-inicio-1280x720.bmp` | 2.764.854 |
| `docs/capturas/rebuild-estudio-1280x720.bmp` | 2.764.854 |
| `docs/capturas/rebuild-ajustes-1280x720.bmp` | 2.764.854 |
| `docs/capturas/rebuild-oscuro-1280x720.bmp` | 2.764.854 |
| `docs/capturas/rebuild-estudio-disabled-1280x720.bmp` | 2.764.854 |

| Paso | verify | matrix |
|---|---|---|
| Tras recaptura | PASS | 4/4 |

Sigue deshabilitado con motivo: FADE, EMITIR, pantalla completa,
reordenar escenas, LUT A/B, dual 9:16 (solo CLI), reasignar atajos,
nodo ESCALA, selector de perfiles. El arrastre en vídeo cubre widgets
del lienzo; una fuente de captura no tiene recuadro de widget.

**probado:** verify, matrix 4/4, tests UI, ventana Wayland, BMP
guardados.
**sin probar:** arrastre real en ventana nativa, Win32, ARM64 runtime,
fotograma de portal, aspecto de capturas.
**pendiente:** revisión humana. No se declara la UI aprobada.

## 30. Higiene y fast-forward local de `main`

2027-01-01. Worktree `/home/marcy/Desktop/liucast test/wt-ui-integracion`.
Sin push, sin `.ok`, sin secretos, sin emisión real, sin analizar
capturas y sin tocar el checkout sucio del usuario.

Higiene posterior al cableado: Buscar (hit 39) ya no abre el registro
de errores; Errores usa hit 54; la lista Fuentes tiene scroll y usa
títulos de nodo; PREVIEW/PROGRAM muestran chrome de widget para
mover, redimensionar y ocultar; Ajustes → Tema expone sliders RGB
del editor de tokens. Studio Lite sigue rasterizando 1:1 a escala
física 100. Clippy `type_complexity` en `monitor_wells` quedó
factorizado.

| Paso | verify | matrix |
|---|---|---|
| Higiene post-integración | PASS | 4/4 |

`main` avanzó en local por fast-forward. `origin/main` no se actualizó.

**probado:** tests UI 68, verify, matrix 4/4, hits de Buscar/Errores/
Fuentes/sliders.
**sin probar:** arrastre real de widgets en ventana nativa, Win32,
ARM64 runtime, aspecto de capturas.
**pendiente:** revisión humana. No se declara la UI aprobada.

## 29. Integración del rebuild UI en `ui-integracion`

2027-01-01. Worktree `/home/marcy/Desktop/liucast test/wt-ui-integracion`.
Blood 0.0.30. Sin push, sin `.ok`, sin secretos, sin emisión real, sin
analizar capturas y sin tocar el checkout sucio del usuario.

Fusiones `--no-ff`, en orden: `ui-components` (`50d5c83`), `ui-render`
(`ea699ae`), `ui-screens` (`e961d9a`), `ui-qa` (`2f087ed`). Tras cada
fusión hubo arreglo mecánico de rustfmt/clippy. `xtask verify` y
`xtask matrix` 4/4 pasaron después de esos arreglos.

Cableado del coordinador: módulos `tokens`, `components`, `scale`,
`preview`, `icons`, `freetype` y `wayland`; `tokens.blood` en
`build.rs`; Wayland antes que X11; `draw_text_ex` mezcla cobertura
FreeType completa; preview casual por `preview.rs`; `PREVIEW_MAX_*`
1920×1080; `MoveSource` / `ResizeSource` / `SetSourceVisible` llegan
al motor; etiquetas Blood conservan Unicode imprimible. Los listeners
Wayland quedaron en tablas `'static` y cubren todos los eventos de la
versión enlazada: sin eso el primer `poll_event` caía en SIGSEGV.

| Paso | verify | matrix |
|---|---|---|
| Tras cableado + arreglo Wayland | PASS | 4/4 |

`liucast ui --workspace rebuild-walk` imprimió `backend=Wayland` y
KWin informó geometría 1280×720. Capturas BMP (no abiertas):

| Archivo | Bytes |
|---|---|
| `docs/capturas/rebuild-inicio-1280x720.bmp` | 2.764.854 |
| `docs/capturas/rebuild-estudio-1280x720.bmp` | 2.764.854 |
| `docs/capturas/rebuild-ajustes-1280x720.bmp` | 2.764.854 |
| `docs/capturas/rebuild-oscuro-1280x720.bmp` | 2.764.854 |
| `docs/capturas/rebuild-estudio-disabled-1280x720.bmp` | 2.764.854 |

Comprobado en código/logs: ventana 1280×720; copys de lista vacía;
recorte de texto largo en `draw_text_ex`; motivos de FADE, EMITIR,
pantalla completa, LUT A/B, ReorderScene, atajos y editor de tokens.

Sigue deshabilitado con motivo: FADE, EMITIR, pantalla completa,
reordenar escenas, LUT A/B, dual 9:16 (solo CLI), reasignar atajos,
nodo ESCALA, selector de perfiles.

Pendiente de dueño: Studio Lite sigue forzando escala física 100;
el banner stdout sigue anunciando atajos Lite; portal de captura;
Win32 y ARM64 en runtime; nitidez de píxeles (sin análisis de imagen).

**probado:** fusiones, verify, matrix host check/clippy, tests UI,
ventana nativa Wayland, capturas guardadas.
**sin probar:** Win32, ARM64 runtime, fotograma real de portal,
aspecto de las capturas.
**pendiente:** revisión humana de la UI. No se declara aprobada.

## 28. Pin Blood 0.0.30 y lote ABI sin perder rendimiento

2027-01-01. Rama **integracion-blood**. Sin push, sin `.ok`, sin secretos,
sin emisión real y sin tocar el diseño de UI ni el checkout sucio del
usuario. Toolchain del host: `blood 0.0.30 (#b47e811c, store vintage #0a10e4f8)`.

No quedaban commits de migración fuera de `integracion-blood`: A, B, QA,
`blood-migracion` y `qa-pruebas` ya eran ancestros. El trabajo sucio de
Studio Lite / UI no se fusionó.

| Paso | verify | matrix |
|---|---|---|
| Pin 0.0.30 + lote v56–v59 | PASS | 4/4 |

Blood 0.0.30 acepta las fuentes existentes; `blood rewrite --to 0.0.30`
solo cambió `toolchain:` en `blood/workspace.blood`. CI, frontera y QA
quedaron alineados al pin. `crates/blood/build.rs` pasa `--release` a
`blood build` cuando Cargo compila release.

Microbench release, Linux x64, 20 000 llamadas por operación (lote: 4 096,
tope ABI):

| Kernel | Rust | Blood por llamada | Blood lote 4096 |
|---|---:|---:|---:|
| conversión | 127 µs | 759 µs | 128 µs vs Rust 25 µs |
| FLV tag | 9,6 µs | 786 µs | 132 µs vs Rust 2,0 µs |
| reconexión | 117 µs | 624 µs | 24 µs vs Rust 25 µs (empate de lote; producción llama de a una) |
| plan de escala | 198 µs | 774 µs | 150 µs vs Rust 47 µs |

32 conversiones (tamaño de grafo): Rust 301 ns, lote Blood 912 ns.

Llamadores de producción **sin conmutar**: `resolve_conversion`,
`FlvMuxer::write_tag`, `ReconnectPolicy::delay_for`, `plan_scale`. Coinciden
en resultado con Blood. No se añadió dependencia C: no cerraba el hueco
de FFI.

Sigue: 50 % Blood; runtime Windows/ARM64; aprobación visual de la UI;
conmutar un llamador solo si Blood iguala tiempo y resultado.

## 27. Migración Blood A/B, QA e integración

2027-01-01. Rama **integracion-blood**. Sin push, sin `.ok`, sin secretos,
sin emisión real y sin tocar el diseño de UI. Builds con
`BLOOD_TOOLCHAIN=0.0.23`.

Partición: A grafo/nodos/config/presets; B vídeo/audio/emisión/detección;
QA reproducción. Archivos compartidos solo el coordinador.

| Unión | verify | matrix |
|---|---|---|
| A | PASS | 4/4 |
| B | PASS | 4/4 |
| QA | PASS | 4/4 |
| ABI v44–v55 | PASS | 4/4 |

Errores corregidos, cada uno en commit propio: JSON `1e999`; base64 con
bits de pad no canónicos; `rtmp://` sin host; `Rect::clamp_to` con NaN;
coordenadas `x=1e20` al cargar grafo; pánico UTF-8 en chroma key; kernel
RTMP que rechazaba CSID 0 y 1.

No viable ahora: JSON/`.lcg`; geometría `f64` en ABI `u32`; `core` y
`codec` `no_std`; frames, audio, SIMD, sockets, TLS, secretos y FFI de
sistema; sustituir llamadores Rust mientras el FFI por operación sea más
lento (20k conversiones: Blood ~681 µs, Rust ~8 µs).

Sigue: lote ABI o kernels in-process; 50 % Blood; pin Blood 0.0.23 frente
al 0.0.30 del host; runtime Windows/ARM64; aprobación visual de la UI.

## 26. UI nueva casual desde cero; pausa para aprobación

2027-01-01. Rama **ui-nueva-casual**. Se restauró `CLAUDE.md`. No hubo push,
no se abrió `.ok`, no se analizaron imágenes, no se emitió a plataformas
reales y no se usaron secretos.

- Layout, paleta, textos y navegación viven en `blood/core/design.blood`.
  Rust rasteriza comandos, abre X11/Win32 y conserva el motor.
- Tema claro crema por defecto; **Tema oscuro** cambia a carbón. Coral
  para Grabar/Emitir, cobalto para selección, amarillo y menta para
  categorías. Bordes de 2 px, esquinas poco redondeadas, botones grandes,
  textos en español.
- Primer uso guiado al abrir. Login, claves, LUT y alta de nodos/widgets
  siguen conectados al motor. FUNDIDO y EMITIR explican cómo resolver
  su indisponibilidad. EN VIVO / EN ESPERA usan color y texto.
- Arranque: `cargo run -p liucast-app -- ui`. Esc cierra el asistente.
  F1 ayuda, F2 entrar, F3 claves, F4 LUT.

Capturas BMP del framebuffer, guardadas sin abrir:

| Archivo | Bytes |
|---|---:|
| docs/capturas/nueva-inicio-1280x720.bmp | 2.764.854 |
| docs/capturas/nueva-estudio-1280x720.bmp | 2.764.854 |
| docs/capturas/nueva-estudio-1600x900.bmp | 4.320.054 |
| docs/capturas/nueva-login-1280x720.bmp | 2.764.854 |
| docs/capturas/nueva-claves-1280x720.bmp | 2.764.854 |
| docs/capturas/nueva-lut-1280x720.bmp | 2.764.854 |
| docs/capturas/nueva-oscuro-1280x720.bmp | 2.764.854 |
| docs/capturas/nueva-anadir-1280x720.bmp | 2.764.854 |

| Estado | Evidencia |
|---|---|
| Hecho y probado | Blood 0.0.23 check/test/lint; 45 pruebas UI; headless `ui`; acciones de motor CUT/paneles/mezcla |
| Hecho y probado | Ventana X11 real abierta con la UI nueva |
| Hecho sin probar | Revisión visual humana, Windows/ARM64 runtime, captura física |
| Pendiente | Aprobación del usuario; FUNDIDO real; EMITIR local; 50 % Blood |

## Alcance y documentos

- Se revisaron [HANDOFF_OPT.md](HANDOFF_OPT.md), [ARCHITECTURE_SPEC.md](docs/ARCHITECTURE_SPEC.md), [la frontera Blood/Rust](docs/blood-rust-boundary.md), código, estado e historial Git.
- **CLAUDE.md no se encontró** en el proyecto ni en la carpeta contenedora consultada. No se inventaron sus instrucciones. Este PROGRESO.md tampoco existía y se crea por petición del usuario.
- Se aplicó la petición más reciente: diagnosticar y detenerse, sin continuar la UI ni conectar plataformas.
- Esta fase no corrigió código de producción, no modificó/eliminó/relajó pruebas, no abrió `.ok`, no usó credenciales y no emitió a plataformas reales. No hubo commit ni push.
- Las sondas adicionales contienen únicamente código propio Rust/Blood; no se instaló ninguna dependencia. Los programas y mediciones se conservan fuera del repositorio, en el directorio de sesión `files/phase0`.

## 1. Qué compila y qué está probado

**Compilar no equivale a ejecutar, ni a superar QA.** Se produjeron binarios release reales para los cuatro destinos; se comprobaron formatos y arquitecturas, no sólo `cargo check`.

| Plataforma | Arquitectura | Aplicación release enlazada | Blood real | Ejecución en este diagnóstico |
|---|---|---|---|---|
| Linux | x64 GNU | **Probado:** ELF x64 | staticlib y llamada Rust→Blood ejecutada | Pruebas, self-test, sonda X11 y grabación sintética local; captura real y UI completa sin probar |
| Linux | ARM64 musl | **Probado:** ELF ARM64 estático | Sí; símbolos `liucast_blood_probe` y `blood_thread_enter` presentes | **Sin probar:** no se dispone de host ARM64 ni QEMU |
| Windows | x64 MSVC | **Probado:** PE32+ x64 | DLL real generada con `LIOCAST_BLOOD_SKIP_BUILD=0` | **Sin probar:** no se ejecutó Windows/Wine |
| Windows | ARM64 MSVC | **Probado:** PE32+ ARM64 | DLL real generada con `LIOCAST_BLOOD_SKIP_BUILD=0` | **Sin probar:** no se dispone de Windows ARM64 |

La matriz Rust también pasa `cargo check --workspace --all-targets` para Linux ARM64 **GNU**. Ese triple no se enlazó como aplicación completa; el ejecutable ARM64 release probado usa **musl**.

Comandos de enlace ejecutados desde la raíz del repositorio:

```bash
cargo build --release -p liucast-app
RUSTFLAGS="-C linker=$(rustc --print target-libdir)/../bin/rust-lld" cargo build --locked --release -p liucast-app --target aarch64-unknown-linux-musl
LIOCAST_BLOOD_SKIP_BUILD=0 cargo xwin build --locked --release -p liucast-app --target x86_64-pc-windows-msvc
LIOCAST_BLOOD_SKIP_BUILD=0 cargo xwin build --locked --release -p liucast-app --target aarch64-pc-windows-msvc
cargo run -p xtask -- windows-dll --target x86_64-pc-windows-msvc
cargo run -p xtask -- windows-dll --target aarch64-pc-windows-msvc
```

Los dos últimos comandos validaron las seis exportaciones requeridas de las DLL existentes. El SDK MSVC de cargo-xwin ya estaba instalado. Las DLL importan UCRT y `VCRUNTIME140.dll`: **no está probado que un Windows limpio disponga de los redistribuibles adecuados**, y el empaquetado debe comprobarlo para cada arquitectura.

### Gates y pruebas actuales

| Comprobación | Resultado |
|---|---|
| `cargo run -p xtask -- verify` | **Falla** en `cargo fmt --all -- --check`; no alcanza el resto del gate |
| `cargo run -p xtask -- matrix` | **Falla**: check pasa en los cuatro triples; Clippy con `-D warnings` falla en los cuatro |
| `cargo test --workspace --no-fail-fast -- --test-threads=1` | **606 pasan, 11 fallan, 12 ignoradas preexistentes**; el único target fallido es `liucast-ui --lib` |
| UI | 46 pasan, 11 fallan, 1 ignorada preexistente |
| UI-core | 51 pasan |
| App, pruebas dirigidas | 47 pasan, 1 ignorada preexistente; integración de reconexión: 1 pasa |
| Blood del proyecto | core: 3; probe: 1; probe-win: 1; pasan check/tests/lint, sin hallazgos de lint |
| Release `self-test` | Pasa: 2 tracks, 8 bloques, 20.844 bytes |
| Release `probe` | Pasa: round-trip real Blood devuelve `tsacuil`; detecta dos GPU AMD |
| Release `ui --headless --mock --duration-ms 2000` | Pasa: 41 eventos/snapshots; RSS inicio/pico/final: 49.428 kB |

El modo headless/mock **no demuestra fluidez de la ventana nativa ni captura real**. `matrix` omite automáticamente la construcción Blood en los triples cruzados; las construcciones reales descritas arriba se hicieron por separado.

Bloqueos de Clippy:

- Linux: `label` tiene demasiados argumentos y hay `unwrap` después de comprobar `snapshot.config.is_some()`, en [studio.rs](crates/ui/src/native/studio.rs).
- Windows: importación incondicional de `RtmpsSink` aunque la implementación viva es Linux, en [control](crates/control/src/lib.rs). Este problema ya está en el código comprometido, no sólo en la nueva pantalla.

Las cifras de éxito antiguas de HANDOFF son **históricas**, no describen el worktree actual.

## 2. Funcionalidad: probado, sin probar y pendiente

| Área | Probado | Hecho sin probar de punta a punta / pendiente |
|---|---|---|
| Grafo | Validación tipada/DAG, parámetros, bypass, deshacer/rehacer, persistencia y aislamiento PREVIEW/PROGRAMA: pruebas de core pasan | Ejecutar arbitrariamente todo el grafo como pipeline multimedia; el pipeline vivo conserva estructura fija |
| Nueva pantalla | Existe renderer de estudio, monitores, viewport, minimapa, inspector y redimensionado | No aprobada; 11 regresiones de interacción/render; no constituye una maqueta final validada |
| PREVIEW | Worker de captura independiente del grabador y sink de último frame en el código | Consentimiento portal/captura real, cierre/reapertura y rendimiento nativo sin probar en esta fase |
| PROGRAMA | El grabador arranca con el grafo confirmado; editar PREVIEW no lo cambia | CORTAR durante grabación/emisión no está soportado; FUNDIDO está deshabilitado, no existe mezcla temporal real |
| LUT y audio | Pruebas de filtros, LUT 1D/3D, mezcla y codec pasan; grabación sintética produce MKV | No se hizo un flujo interactivo completo con fuentes y audio físicos |
| Grabación | Self-test y dual sintético local release ejecutados | 1080p30 dual estable, captura física prolongada, recuperación sostenida y Windows: pendientes |
| OAuth | Código de PKCE, URLs, intercambio y almacén; pasan pruebas/contratos locales | Login real Twitch/YouTube, renovación, revocación y registro de apps: sin probar, no se simularon logins |
| Stream keys | Preparación de salidas consulta `SystemSecretStore`; pruebas sin credenciales reales pasan | Llavero real en todos los OS/arquitecturas, bloqueo/desbloqueo y UX: sin probar |
| RTMPS | Transporte Linux existe; pruebas del workspace pasan | La UI **conecta ingest pero no reenvía frames de vídeo**; RTMPS no vivo en Windows; sesión audiovisual completa contra servidor local pendiente |
| Primer uso | — | Asistente de onboarding, accesibilidad, escalado del sistema y QA desde 1280×720 pendientes |

Defectos de UI observados en código y fallos de pruebas:

- Solapamientos entre botones/hitboxes de tarjetas compactas y filas; marquee/minimapa y zonas de arrastre requieren corrección.
- Varias expectativas antiguas de EMITIR/telemetría no corresponden a los nuevos estados; deben revisarse **sin borrar ni debilitar garantías**, y distinguir disponibilidad de sesión activa.
- Escenas/fuentes siguen usando pestañas heredadas; sin selección, el panel derecho muestra módulos en vez de un inspector coherente.
- `EN VIVO` todavía puede rotular disponibilidad de un nodo sin sesión activa: no cumple la regla de estado inequívoco.
- Tiempo y disco no ofrecen todavía todos los datos requeridos; brillo/scanlines reutilizan efectos antiguos y no son un acabado aprobado.
- Hay clones de snapshots/framebuffers y render de capas intermedias: no se midió el coste real de la ventana de LiuCast.

Las 11 pruebas fallidas están registradas en `/tmp/liucast-phase0-workspace-tests.log`: dos sobre EMITIR, tres sobre filas/pestañas, dos sobre tarjetas de módulos, dos sobre marquee y dos de render general/1280×720. No se corrigieron en Fase 0 porque la orden vigente fue diagnosticar y detenerse.

## 3. Cuánto Blood hay realmente

| Código propio de producción | Archivos fuente | Líneas medidas |
|---|---:|---:|
| Rust | 120 | 66.855 |
| Blood | 3 | 96 |
| Assembly en archivos propios separados | 0 | 0 |
| Total | 123 | 66.951 |

**Blood: aproximadamente 0,143388 %, no 50 %.** Las tres fuentes Blood tienen incluso sólo 148 líneas físicas contando blancos/comentarios/pruebas: no hay un núcleo Blood grande oculto en esta medición.

Método reproducible: scanner propio Rust `files/phase0/loc.rs`, salida por archivo `loc.tsv`. Recorre `crates/` y `blood/`, incluyendo el renderer no seguido por Git; excluye manifests Blood, carpetas de pruebas/benches/examples/target/vendor/generated, bloques `#[cfg(test)]`, funciones `#[test]` y tests Blood, líneas vacías/comentarios. No cuenta compilador, std/toolchain ni terceros. Assembly inline/intrinsics permanece contado dentro de Rust.

Es un **conteo léxico, no un parser completo de Rust/Blood**: strings raw complejos, atributos condicionales compuestos o fuentes generadas no identificadas podrían alterar el total. Sirve como línea base auditada por archivo, no como certificación exacta de cumplimiento. Antes de imponer el gate del 50 % hay que cerrar estas reglas y sus casos de prueba.

Manteniendo tamaño total equivalente, habría que **sustituir al menos 33.380 líneas Rust por Blood**. No sumar relleno ni duplicar implementaciones para subir el porcentaje.

## 4. Sondas pequeñas de Blood

Toolchain instalado: Blood **0.0.23**, compiler `#304e45c1`, store `#ce5d0f30`; Rust/cargo **1.100.1**.

### UI e interacción

- Blood exporta `phase0_draw`: rellena un framebuffer propio y cambia el color según selección; `phase0_click`: hit-testing de un botón.
- Sus tests pasan. Un host Rust ejecuta la ABI real, registra/desregistra el hilo y comprueba traps, píxeles, selección, borde excluido y ancho inválido.
- **1.000 dibujados de 320×180: 112,88 ms** en esta sonda release. No equivale al render de LiuCast ni garantiza 1080p30.
- Se abrió una ventana **X11 real** durante 500 ms; Rust pintó un rectángulo usando color/estado calculados por Blood. No se probó clic físico ni se implementó un toolkit completo.
- `libphase0_ui.a`, `libphase0_ui-arm64.a` y las DLL x64/ARM64 Windows se compilaron; `llvm-readobj` confirmó arquitecturas y exports.
- Además enlaza un host Rust/Blood **ELF ARM64 musl estático**. No se ejecutó.
- La guía menciona `pkg/ui`, pero **no se descargó ni se demostró su shell nativa**; su mera documentación no prueba compatibilidad ni cumplimiento de dependencias sólo C.

Conclusión: **UI propia híbrida Blood + shell Rust/C es viable en Linux x64 y enlazable en los otros destinos**. UI totalmente Blood, toolkit multiplataforma completo y rendimiento de producción siguen sin demostrar.

### Llamadas a C y cross-compilación

- Linux x64: programa Blood llama realmente a `getpid` de libc, comprobado por ejecución e importación `getpid@GLIBC_2.2.5`; dos tests pasan. También se comprobó `abs`.
- Se añadió `getpid` porque `abs` con literales puede optimizarse: no basta como prueba de una llamada C en runtime.
- Windows x64/ARM64: ejecutables Blood PE reales importan `_getpid` de UCRT. Enlazados, **no ejecutados**.
- Linux ARM64: staticlib Blood y host Rust/Blood enlazan; un **ejecutable Blood autónomo con libc no enlazó** con el entorno disponible. GNU falla por `crtbeginS.o`/`libgcc`; musl por sysroot/CRT. Una segunda tentativa con el libc/CRT suministrado por el target Rust también fue rechazada por el linker del compilador Blood. El camino híbrido Rust sí funciona para enlazar: no se oculta la diferencia.
- Windows `staticlib` fue rechazado explícitamente por Blood; el camino disponible es `cdylib`/DLL. Los comandos existentes `xtask windows-dll` pasan para ambas arquitecturas.

## 5. Rendimiento medido, no prometido

Prueba **local sintética** release, ~3 s: 1920×1080 + 1080×1920, objetivo 30 fps, H.264 VAAPI + AAC, 6 Mbps por carril.

| Métrica | Resultado |
|---|---:|
| FPS efectivos | **15,62** |
| Paquetes de vídeo | 49 por carril |
| Drops de colas/sink registrados | 0 |
| Deriva A/V final | −22 ms |
| Latencia vídeo media / p95 / máxima | 22,20 / 22,81 / 132,63 ms |
| Latencia audio media / p95 | 139,14 / 139,14 ms |
| CPU media / máxima | 100,7 % / 160,4 % (escala multicore) |
| GPU media / máxima | 3,8 % / 13,0 % |
| RSS inicio / pico / final | 83.564 / 104.160 / 86.624 kB |

**No cumple dual 1080p30**. Cero drops contabilizados no significa mantener 30 fps; la producción de frames puede ser lenta. Tres segundos tampoco demuestran ausencia de fuga ni estabilidad prolongada. Los ~21,7 fps de HANDOFF son históricos y no son un “antes” comparable: faltan misma duración/carga/fuentes y repetición. No hubo optimización en esta fase, por lo que no se presenta un “después” ficticio.

## 6. Arquitectura modular propuesta

1. **Dominio Blood**: reducer de UI, comandos/snapshots versionados, estado PREVIEW/PROGRAMA, historial, layout/persistencia, planificación/validación de grafo, inspector, onboarding y políticas de disponibilidad. Sin handles OS ni secretos.
2. **Presentación Blood + shell Rust**: geometría, hit-testing y primitivas visuales propias; shell mínima para eventos, ventanas/DPI y render. Vídeo se presenta aparte, sin efectos de consola sobre monitores.
3. **Runtime multimedia Rust/Assembly**: captura, buffers/pools, composición/LUT/conversión, audio, encoders hardware, reloj y sinks. Colas acotadas; último frame para monitores; ninguna dependencia de la frecuencia de UI para grabar.
4. **Adaptadores OS Rust/ABI C**: X11/PipeWire/VAAPI/ALSA en Linux; Win32/DXGI/D3D11/WASAPI/Media Foundation en Windows. Capacidades y fallos explícitos, no defaults con forma de éxito.
5. **Servicios de identidad/red separados**: almacén seguro del OS, OAuth real y transporte TLS/RTMPS. Sólo IDs/estado cruzan al dominio; secretos, audio y frames quedan fuera de Blood.
6. **QA/medición**: casos dorados Blood/Rust, ABI/traps/ownership, interacciones nativas, fallos, latencias p95 y soak; compilación **y ejecución** en los cuatro destinos.

Se preserva [la frontera vigente](docs/blood-rust-boundary.md): Blood fuera de captura/audio/encode/red y sin medios/secretos. Una futura extensión para primitivas visuales de UI debe versionar explícitamente la ABI, no reutilizar el transporte de frames multimedia.

### Dependencias C: mínimas y justificadas, no añadidas ahora

| Componente / versión observada | Licencia local | Destinos propuestos | Justificación / estado |
|---|---|---|---|
| X11 1.8.14 | MIT AND X11 | Linux x64/ARM64 | Ventana/eventos; sonda x64 ejecutada, ARM64 sin probar |
| PipeWire 1.6.12 | MIT; componentes LGPL-2.1+ | Linux x64/ARM64 | Captura portal/audio del sistema; integración existe, flujo real actual sin probar |
| libva paquete 2.24.1; API pkg-config 1.24.0 | MIT | Linux x64/ARM64 con driver compatible | Encode hardware; VAAPI x64 usado en benchmark, hardware ARM64 sin probar |
| ALSA 1.2.16.1 | LGPL-2.1+ | Linux x64/ARM64 | Audio físico; conservar sólo si PipeWire no cubre los dispositivos necesarios |
| D-Bus 1.16.6 | AFL-2.1 OR GPL-2.0+ | Linux x64/ARM64 | Portal/Secret Service; elegir/documentar opción de licencia y enlaces |
| libc GNU del host 2.44+r95; musl del target Rust | LGPL-2.1+ para libc GNU; musl MIT | Linux | Runtime OS; versión musl exacta pendiente de inventario del toolchain, no se finge un pin |
| Win32/DXGI/D3D11/WASAPI/UCRT/VC Runtime del SDK instalado | Licencias de Microsoft/redistribución OS | Windows x64/ARM64 | APIs OS/runtime, no un framework extra; inventario exacto de SDK y redistribuibles pendiente |
| **Candidato:** OpenSSL 4.1.1 | Apache-2.0 | Windows/Linux x64/ARM64 | Sustituir TLS propio reduce riesgo y mantenimiento; sólo instalado en host, adaptación/builds cruzados sin probar |
| **Opcional:** componentes mínimos C/ASM de FFmpeg 9.1 | Upstream configurable; **paquete local GPL-3.0-only** | Windows/Linux x64/ARM64 | Considerar sólo para sustituir codec/mux/resample con equivalencia funcional; no adoptar el paquete local |

El FFmpeg instalado habilita numerosas bibliotecas, GPL y componentes no limitados a C/Assembly. **No cumple por defecto la política de dependencias mínimas sólo C**. Un candidato futuro debe compilarse con lista explícita de componentes/transitivas, licencia compatible y pruebas por destino; el uso de su ejecutable como herramienta de medición no lo convierte en dependencia de LiuCast. No se propone GTK/GStreamer ni un paquete Blood externo sin auditar.

Las versiones observadas no son todavía un lockfile de producto. Antes de aceptar cualquier nueva dependencia: pin de fuente/hash, licencia/SPDX, transitivas, reproducibilidad y soporte compilado/ejecutado por plataforma. Las APIs OS existentes no deben vendérsele al usuario como “cero requisitos de sistema”.

### Plan realista para el 50 % Blood

1. Cerrar medición reproducible, con pruebas de exclusión de tests/generados/terceros y strings/atributos. Gate informativo primero; no afirmar cumplimiento.
2. Versionar ABI y migrar layout/reducer/persistencia con casos dorados y fallback explícito; retirar Rust equivalente sólo tras paridad, sin borrar sus garantías de prueba.
3. Migrar grafo/planificación/historial y presentación real. UI + UI-core + graph actuales suman **14.915 líneas**: aun sustituyéndolas todas a igual tamaño, Blood llegaría sólo a **~22,4 %**. “Reescribir la UI en Blood” no basta.
4. Inventariar y migrar lógica de aplicación, widgets, dominio de plataformas, configuración, serializadores y parsers **fuera de hot paths**, con equivalencia y mediciones por módulo. Después de los tres módulos anteriores todavía faltarían **18.465 líneas equivalentes**.
5. Si los módulos compatibles con la frontera no bastan, hay que elegir y demostrar una alternativa: sustituir implementaciones multimedia Rust por APIs OS/dependencias C mínimas con paridad, o revisar la frontera después de benchmarks de Blood. No mover audio/frames a Blood sólo para cumplir una cuota.
6. Recontar tras cada sustitución real; retirar duplicados únicamente cuando la implementación nueva esté probada. Alcanzar `Blood >= Rust + Assembly` sobre producción propia bajo la metodología acordada.

**No está demostrado que el 50 % sea alcanzable manteniendo simultáneamente toda la implementación y la frontera actual.** Sí está demostrado que la cifra actual está muy lejos y que la UI sola no alcanza. El plan necesita inventario de módulos migrables y prototipos/benchmarks, no relleno ni una promesa de líneas.

## 7. Cambios recientes y lo que sigue

Rama encontrada: `fix/qa-phase2-phase3`, HEAD `a6a051e`. Cambios comprometidos recientes verificados:

- `a6a051e`: cache de probes `dlopen/dlsym` en captura.
- `33ca7ff`: conexión de `RtmpsSink` y trust roots del sistema, Linux.
- `47d5bef`: validación de `supported_groups` en TLS.
- `08ee15d`: salida stdout tolerante a errores y entrada de stream key por stdin.
- `961ea5b`: grabación falla ante drops de sink y finaliza MKV con señales.
- `3330b7b`: LUT/key/color/filter chain; `31e1a57`: mixer y telemetría; `325792f`: paneles/inspector.

Además hay cambios **sin commit anteriores a este diagnóstico** en app, record_live, UI-core y UI, y el nuevo [studio.rs](crates/ui/src/native/studio.rs) no está seguido por Git. La nueva pantalla todavía está en transición; no se atribuyen esos cambios al HEAD. No se descartaron archivos del usuario.

**Siguiente paso, sólo cuando se autorice continuar:** recuperar gates y regresiones sin relajar pruebas; luego Fase 1 de maqueta navegable/screenshot/crítica y aprobación. Fase 2: flujos reales, apps/permisos OAuth, llavero y RTMPS audiovisual contra servidor exclusivamente local. Fase 3: modularización, QA de fallo y optimización comparativa release, con soak prolongado y ejecución Windows/ARM64.

El diagnóstico se detiene aquí. No se hizo una nueva implementación de UI ni se solicitó autenticación real.

## 8. Continuación aprobada: estudio, Blood y recuperación de QA

El usuario autorizó continuar autónomamente y después pidió evitar procesar
capturas. Esta continuación usa pruebas de interacción, comprobaciones de
framebuffer en memoria y métricas textuales; no genera ni evalúa nuevas
capturas de pantalla. No se abrió `.ok`, no se usaron secretos, no hubo emisión
a plataformas reales, commit, push, instalación de dependencias ni eliminación
de archivos del usuario. Se preservaron los cambios heredados del worktree.

### Hecho y probado

- Recuperadas las 11 regresiones de UI de Fase 0: hitboxes de filas/tarjetas,
  marquee con coordenadas negativas, clipping y contratos de disponibilidad.
  No se borraron pruebas ni se relajaron gates; las expectativas obsoletas se
  sustituyeron por contratos de estado explícitos.
- Pantalla única con monitores, viewport, minimapa, zoom/desplazamiento,
  inspector, mixer y paneles persistentes: estructura e interacción probadas
  a 1280x720 y otros tamaños, sin evaluación visual de imágenes.
- Geometría real en [studio.blood](blood/core/studio.blood), compartida por las
  dos sondas con workspace interno. ABI `liucast_blood_studio_layout_v1`,
  validación de slices/versión/respuesta, registro de hilo y propagación de
  traps. El fallback Rust se informa en UI y log; no se presenta como Blood.
- Frames PREVIEW/PROGRAMA inmutables compartidos mediante `Arc<Vec<u32>>`:
  CUT comparte almacenamiento, publicar otro PREVIEW no modifica PROGRAMA ni
  snapshots anteriores. El viewport guarda sólo los rectángulos de overlays,
  no clona el framebuffer completo para restaurarlos.
- Brillo/scanlines de chrome ya no cambian argumentos de filtros multimedia
  ni reinician el worker PREVIEW. Pruebas verifican que tampoco alteran los
  píxeles de vídeo del monitor.
- Ctrl+Z, Ctrl+Y/Ctrl+Shift+Z, Ctrl+S y Ctrl+F, con modificadores en X11/Win32
  y respeto del foco de modal/renombrado/inspector/buscador.
- Disponibilidad rotulada `LISTO`, no `EN VIVO`, en módulos, nodos e inspector.
  Estado de salida distingue `INICIANDO REC`, `GRABANDO` y `EN VIVO`.
- EMITIR no expone un control de inicio mientras falte el puente audiovisual;
  indica `CONFIGURA SALIDA` o `PUENTE A/V PENDIENTE`. Detener una sesión activa
  conserva su hitbox y contrato de eventos. Conectar ingest solo no equivale
  a transmitir vídeo/audio.

### Última validación

| Comprobación | Resultado |
|---|---|
| `cargo run -p xtask -- verify` | **PASS:** fmt, Clippy, tests, self-test y Blood check/test/lint |
| Tests Rust del gate | **619 pasan, 0 fallan, 12 ignoradas preexistentes** |
| Blood workspace | **7 pasan**, sin hallazgos de lint; las ejecuciones posteriores reutilizan caché |
| `cargo run -p xtask -- matrix` | **4/4 PASS**, check + Clippy, no ejecución nativa cruzada |
| DLL Blood x64 y ARM64 | **Enlazadas**, máquina PE y siete exports requeridos verificados |
| Release Linux x64 | Ejecutados probe real Blood, self-test y grabación sintética dual local |
| Release UI headless/mock, 5 s | 101 eventos/snapshots; RSS inicio/pico/final **49.580 kB**; no demuestra fluidez de ventana nativa |

| Plataforma | Arquitectura | Release enlazada con Blood real | Probado en ejecución | Sin probar |
|---|---|---|---|---|
| Linux | x64 GNU | Sí | Gates, probe, self-test, headless y dual sintético | Flujo completo con fuentes físicas y UI nativa prolongada |
| Linux | ARM64 musl | Sí | No | Todo runtime; GNU sólo check/Clippy |
| Windows | x64 MSVC | Sí | No | UI, captura, grabación y carga DLL en Windows limpio |
| Windows | ARM64 MSVC | Sí | No | Todo runtime y redistribuibles UCRT/VCRUNTIME |

### Medición release local: meta todavía incumplida

Misma clase de carga sintética: 1920x1080 + 1080x1920, 30 fps pedidos, H.264
VA-API + AAC, 6 Mbps por carril, 3 s. No hubo captura física ni emisión.

| Métrica | Línea base Fase 0 | Repetición actual |
|---|---:|---:|
| FPS efectivos | 15,62 | **16,37** |
| Vídeo por carril | 49 paquetes | 51 paquetes |
| Drops contabilizados | 0 | 0 |
| Deriva A/V final | -22 ms | 2 ms |
| Latencia vídeo media / p95 | 22,20 / 22,81 ms | 21,25 / 21,79 ms |
| CPU media / máxima | 100,7 / 160,4 % | 100,6 / 165,1 % |
| RSS inicio / pico / final | 83.564 / 104.160 / 86.624 kB | 83.216 / 104.076 / 86.516 kB |

Las mejoras de copia de UI no se ejercitan en este CLI. La diferencia de FPS
no demuestra una optimización del encoder: ejecuciones demasiado breves y sin
control estadístico. **No se cumple dual 1080p30** y no está demostrada ausencia
de crecimiento de memoria sostenido. Falta benchmark de renderer y pipeline,
optimizar la composición/codificación dual y repetir soak prolongado.

### Blood medido y pendientes

Conteo léxico con el mismo scanner de Fase 0: Rust **67.574 líneas**, Blood
**120**, Assembly separado **0**; Blood **0,177268 %**. Excluye tests, generados,
terceros y manifests; conserva las limitaciones metodológicas de la sección 3.
Faltarían unas **33.727 líneas equivalentes sustituidas** para 50 % a tamaño
constante. La geometría integrada no satisface esa cuota; no se añadió relleno.

| Estado | Trabajo |
|---|---|
| Hecho sin probar en runtime destino | Atajos Win32, loader/DLL y aplicaciones release Windows/ARM64 |
| Pendiente UI/UX | Acabado retro completo, escenas y fuentes simultáneas sin pestañas heredadas, inspector sin selección, asistente inicial, escala/accesibilidad, tiempo y disco reales |
| Pendiente funcional | FUNDIDO real, CUT durante grabación/emisión, ejecución arbitraria del grafo, flujos con dispositivos físicos |
| Pendiente emisión/auth | Puente audiovisual RTMPS + servidor local de prueba, OAuth registrado Twitch/YouTube y llavero real; Windows RTMPS vivo |
| Pendiente rendimiento/arquitectura | Dual 1080p30 estable, benchmark UI, soak, ejecución nativa cuatro destinos y migración modular para 50 % Blood |

Siguiente parte: completar la UX y validar fuentes/PREVIEW/GRABAR físicos sin
capturas de evaluación; implementar y probar el puente RTMPS exclusivamente
contra loopback antes de habilitar EMITIR. Las Fases 1–3 **no están terminadas**.

## 9. Continuación: carriles paralelos y mezclador real (2026-12-30)

Se conservaron los archivos y cambios anteriores. Sin capturas de evaluación,
secretos, acceso a `.ok`, emisión externa, dependencias nuevas, commit ni push.
Las cifras de las secciones anteriores se conservan como historia, no como
estado actual.

### Hecho y probado

- `PortraitVideoWorker` separa composición/conversión/encode vertical del
  horizontal. Mueve el frame sin clonarlo; permite un frame en proceso y uno
  en cola. Saturación descarta el frame raw antes de codificar y contabiliza
  `capture_skipped` vertical; no rompe dependencias H.264 de paquetes ya
  codificados. Cierre drena, hace flush y join, también al salir por error.
  Un fallo opcional vertical se informa sin parar el carril horizontal.
- Prueba determinista con encoder pausado verifica saturación, orden de PTS
  y drenaje. Se conserva la regresión de degradación ante fallo vertical.
- `Compositor` reutiliza el intermedio bilineal y el pase vertical recorre
  slices contiguos. Prueba contra referencia independiente con Fill/Fit/Stretch,
  padding y reutilización preserva la aritmética/rounding bit-exactos.
- Mute, solo y ganancia MIC/MASTER ya llegan al worker de audio antes de
  codificar, no sólo al modelo/vúmetro. Par atómico coherente de ganancias;
  configuración inicial aplicada antes de arrancar, actualizaciones por
  buffer y rampa DSP del master. Regresiones de eventos UI y PCM confirman
  audio audible y silencio al mutear.
- SISTEMA indica `SIN LOOPBACK` y no expone controles activos: no hay captura
  real de ese canal. No se inventan niveles ni un flujo de audio inexistente.
- FPS vertical usa la misma duración multimedia que horizontal; la cifra
  previa calculada por tiempo de pared no era directamente comparable.

### Gates y plataformas actuales

| Comprobación | Resultado |
|---|---|
| `cargo run -p xtask -- verify` | PASS: **623 Rust pasan, 0 fallan, 12 ignoradas preexistentes**; fmt, Clippy, self-test y Blood check/test/lint |
| Blood | 7 pruebas compartidas pasan, ejecuciones posteriores cacheadas; cero hallazgos de lint |
| `cargo run -p xtask -- matrix` | **4/4 PASS**; destinos cruzados son check/Clippy, no runtime |
| Linux x64 GNU release | Compilado/enlazado y ejecutado: dual sintético 60 s y MKV inspeccionados con ffprobe |
| Linux ARM64 musl release | Compilado/enlazado con Blood; **sin probar en ejecución** |
| Windows x64 MSVC release | Compilado/enlazado con Blood; **sin probar en ejecución** |
| Windows ARM64 MSVC release | Compilado/enlazado con Blood; **sin probar en ejecución** |

### Rendimiento release antes/después

Fuente sintética paced, 1920x1080 + 1080x1920, 30 fps solicitados, 6 Mbps por
carril, H.264 VA-API y AAC. Sólo archivos locales, sin captura física.

| Métrica | Antes: serie, 3 s | Después: paralelo + scratch, 60 s |
|---|---:|---:|
| FPS horizontal / vertical | 16,37 / 16,37 | **29,97 / 29,97** |
| Paquetes vídeo por salida | 51 | **1.802** |
| Paquetes audio por salida | — | **2.819** |
| Skips raw / drops sink | 0 / 0 | **0 / 0** en ambas salidas |
| Deriva A/V final | 2 ms | **-6 ms** en ambas salidas |
| Latencia vídeo media / p95 / máxima | 21,25 / 21,79 / — ms | **20,36 / 22,45 / 105,83 ms** |
| CPU media / máxima | 100,6 / 165,1 % | **147,9 / 176,9 %** |
| RSS inicio / pico / final | 83.216 / 104.076 / 86.516 kB | **92.508 / 125.428 / 74.592 kB** |

La comparación tiene duraciones distintas y no es un experimento estadístico.
Una repetición intermedia de 3 s con paralelo y scratch dio 29,54 fps
horizontal y cero skips en ambas salidas. ffprobe confirma H.264 1920x1080 y
1080x1920, 30/1, AAC 48 kHz estéreo y los paquetes declarados en ambos MKV.
El incremento de CPU corresponde a trabajo en paralelo, no a una reducción
del coste total. El RSS final inferior al inicial **no prueba ausencia de
fugas**. Se alcanza aproximadamente 30 fps en este escenario sintético de
un minuto; no se declara cumplida la meta de captura física dual estable ni
fluidez de UI nativa, ni un soak prolongado de memoria.

### Blood y tabla de entrega

Mismo scanner léxico, con sus limitaciones documentadas: Rust **67.745**,
Blood **120**, Assembly separado **0**; Blood **0,176822 %**, no 50 %.
Faltarían **33.813 líneas equivalentes sustituidas** a tamaño constante.
No se añadió relleno ni se afirma cumplimiento.

| Estado | Alcance |
|---|---|
| Hecho y probado | Workers paralelos acotados, fallo/drenaje vertical, bilineal equivalente, eventos mixer y PCM codificado, gates, dual sintético Linux x64 |
| Hecho sin probar | Micrófono físico y cambios de ganancia desde ventana nativa; runtime Windows/ARM64 y redistribuibles en equipos limpios |
| Pendiente | Escenas/fuentes simultáneas, acabado UI, asistente inicial, accesibilidad/escala y telemetría de disco/tiempo; FUNDIDO y CUT durante grabación, grafo arbitrario, loopback; puente A/V RTMPS local, OAuth/llavero; captura física dual y soak prolongado; migración modular al 50 % Blood |

Siguiente parte: completar escenas/fuentes simultáneas y UX disponible sin
controles decorativos; después puente RTMPS audiovisual exclusivamente local
antes de habilitar EMITIR. El proyecto completo sigue **en curso**.

## 10. UI: escenas y fuentes simultáneas; capturas para revisión humana

Continuación del 2026-12-30. Leídos PROGRESO, HANDOFF, arquitectura, estado y
diff de Git. CLAUDE.md sigue sin aparecer en el proyecto/directorio padre.
Se preservó el worktree heredado. Sin secretos, `.ok`, emisión externa,
dependencias nuevas, commit ni push.

### Hecho y probado

- Sustituidas las pestañas izquierdas por tres secciones permanentes:
  **ESCENAS**, **FUENTES** y **AGREGAR**. Cambiar el identificador legacy de
  pestaña ya no oculta las otras listas. No se eliminaron las acciones de
  crear/duplicar/renombrar escenas ni ordenar/mostrar/bloquear/enlazar capas.
- FUENTES muestra los nodos de captura del grafo PREVIEW y las capas/widgets
  del canvas activo. Pulsar una fuente selecciona su nodo para el inspector
  sin iniciar un arrastre ni cambiar PROGRAM. El grafo real se pasa a esta
  lista independientemente del pase de chrome que limpia nodos para no
  pintar fuera del viewport.
- Paginación con botones arriba/abajo en escenas y fuentes: listas largas
  siguen accesibles al reducir paneles. Offsets obsoletos se acotan al último
  elemento disponible; la paginación no altera el grafo ni las escenas.
- Pruebas verifican posiciones, anchos/altos exactos, orden sin solapamiento,
  glifos de ESCENAS/FUENTES y hit-testing a 1280x720, 1600x900 y 1920x1080,
  incluyendo panel estrecho y clamp de ancho. Regresión con ocho escenas y
  diez widgets prueba navegación por clic y acceso al último elemento.
- Las pruebas de arrastre/mock de widgets distinguen ahora el rectángulo del
  monitor del rectángulo de selección de la lista. Ambas interacciones se
  conservan; no se borraron ni relajaron pruebas.

### Capturas guardadas, nunca abiertas ni leídas

Son BMP del **framebuffer del renderer real**, no fotografías de una ventana
del sistema. Estado local sin señal y sin grabación/emisión simuladas. La
validación automática comprobó la escritura y tamaños de archivo mediante
metadatos; **no hubo lectura, apertura ni evaluación visual de imágenes**.
La revisión estética corresponde al usuario.

| Archivo | Estado mostrado | Bytes |
|---|---|---:|
| [estudio-1280x720.bmp](docs/capturas/estudio-1280x720.bmp) | Estudio con escenas, fuentes y widgets | 2.764.854 |
| [estudio-1600x900.bmp](docs/capturas/estudio-1600x900.bmp) | Estudio ampliado | 4.320.054 |
| [estudio-1920x1080.bmp](docs/capturas/estudio-1920x1080.bmp) | Estudio ampliado | 6.220.854 |
| [estudio-inspector-1280x720.bmp](docs/capturas/estudio-inspector-1280x720.bmp) | Nodo de captura seleccionado | 2.764.854 |
| [estudio-renombrar-1280x720.bmp](docs/capturas/estudio-renombrar-1280x720.bmp) | Renombrado de segunda escena | 2.764.854 |

Generación explícita, sin lectura de imágenes:

```bash
cargo test -p liucast-ui dump_ui_bmps_for_visual_review -- --ignored --exact native::tests::dump_ui_bmps_for_visual_review
```

### Validación y pendientes actuales

| Estado | Resultado |
|---|---|
| Hecho y probado | `verify` PASS: **625 Rust pasan, 0 fallan, 12 ignoradas preexistentes**; Blood check/test/lint PASS; exportador manual PASS |
| Compilado/check | `matrix` **4/4 PASS**, Linux/Windows x64/ARM64; los destinos cruzados no se ejecutaron ni se reenlazó su release en esta parte |
| Hecho sin probar | Revisión visual humana de los cinco BMP, clicks/resize en ventanas nativas de Windows/ARM64 |
| Pendiente | Acabado retro completo, asistente inicial, accesibilidad/escala y telemetría de disco/tiempo; FUNDIDO y CUT durante grabación, grafo arbitrario, loopback; puente A/V RTMPS local, OAuth/llavero; captura física dual y soak prolongado; 50 % Blood |

Conteo léxico actualizado: Rust **67.869**, Blood **120**, Assembly separado
**0**; Blood **0,176499 %**. Cuota incumplida. La medición dual de la sección 9
es histórica del pipeline, no un benchmark de esta nueva UI.

Siguiente parte: inspector coherente sin selección y asistente inicial con
estados de disponibilidad reales, preservando acceso a configuración de
salidas; después puente audiovisual RTMPS exclusivamente local. El proyecto
global sigue **en curso**; esta entrega no declara finalizadas sus fases.

## 11. Parte 1: estudio nuevo e independiente en Blood; pausa para aprobación

2026-12-30. La petición nueva sustituye la continuación del diseño anterior:
se creó una maqueta independiente, no otra disposición del estudio legacy.
Leídos HANDOFF_OPT, PROGRESO, arquitectura, estado, diff e historial. CLAUDE.md
no aparece en el proyecto ni en su directorio padre. No se abrió `.ok`, no se
leyeron imágenes, no se imprimieron/guardaron secretos ni hubo emisión externa.

### Respaldo local

Antes del rediseño se preservó el trabajo anterior mediante el commit local
**4913205**, `backup: preserve verified studio before independent Blood redesign`,
en la rama nueva **backup/blood-redesign-20261230**. Revisión acotada de patrones
de credenciales sin coincidencias; no es una auditoría exhaustiva de secretos.
No hubo push ni eliminación de archivos del usuario.

### Diseño desde cero y frontera con el motor

- `blood/core/design.blood` define geometría, colores, textos, catálogo y
  navegación mediante comandos propios; no invoca el layout del estudio viejo.
  Rust valida/rasteriza los comandos y adapta entrada X11/Win32. La presentación
  y el estado local son Blood; la infraestructura nativa/raster no se declara
  migrada íntegramente a Blood.
- Una pantalla con PREVIEW y PROGRAMA arriba, CORTAR/FUNDIDO entre ellos,
  escenas/fuentes a la izquierda, nodos centrales, inspector derecho, mezclador
  y GRABAR/EMITIR abajo, barra de estado. Fondo azul casi negro, cian/magenta/
  ámbar, paneles recortados, rejilla, fuente bitmap del adaptador. Minimap con
  representación de nodos, puertos coloreados, selección, zoom/desplazamiento.
- Login Twitch/YouTube, stream keys, LUT y asistente tienen pantallas navegables.
  No solicitan credenciales ni ejecutan OAuth. Los comandos de medios y edición
  no conectados muestran `[--]`, `SIN MOTOR` o `PARTE 2`; al pulsar explican la
  indisponibilidad. No se muestran métricas ni niveles de audio inventados.
- Tres divisores ajustables y estado conservado durante la sesión; las acciones
  usan las dimensiones reales de la ventana, no coordenadas fijas a 1280x720.
  Los modales bloquean clics a los controles de fondo. Brillo/scanlines solo
  alteran el editor: pruebas comparan ambos monitores sin cambios.
- Atajos: F1 asistente, F2 login, F3 keys, F4 LUT, F5 aviso de grabación,
  F6 aviso de corte, Tab catálogo, +/- zoom, h/l desplazamiento, Esc volver.
- Arranque: `cargo run -p liucast-app -- ui --blood-design`. La ruta aislada no
  inicia captura, preview del motor, red, almacén de secretos ni salidas. La UI
  vieja sigue siendo `ui` sin flag y conserva sus funciones. `--mock` se rechaza
  explícitamente en la nueva ruta.

### Verificación final de esta parte

| Estado | Evidencia |
|---|---|
| Hecho y probado | `cargo run -p xtask -- verify` PASS: **631 Rust pasan, 0 fallan, 13 ignoradas**; las 12 anteriores se conservan y se añade un exportador manual |
| Hecho y probado | Blood check/test/lint PASS: 9 pruebas compartidas, incluidas dos nuevas del diseño; resultados cacheados cuando no cambió el código |
| Hecho y probado | Cuatro pruebas nuevas de UI: textos y posiciones exactas, nodos dentro del editor, clics/atajos, zoom extremo, resize con dimensiones actuales, modales y aislamiento de vídeo |
| Hecho y probado | Ruta real `ui --blood-design --headless` y regresión de CLI; exportador ejecutado explícitamente: 1 prueba PASS |
| Hecho y probado | `cargo run -p xtask -- matrix`: **4/4 PASS**, check + Clippy con warnings como errores; `git diff --check` PASS |
| Hecho sin probar | Estética de las capturas, interacción de ventana nativa, escalado/DPI/accesibilidad y fluidez medida |
| Pendiente tras aprobación | Conectar fuentes, preview/program, nodos, historial/bypass, LUT/audio, grabación, OAuth/llavero y RTMPS local; persistencia de paneles entre ejecuciones y búsqueda textual |

| Plataforma / arquitectura | Compilación comprobada ahora | Ejecutado ahora | Sin probar |
|---|---|---|---|
| Linux x64 | check/Clippy y binario debug con Blood real | pruebas host y maqueta headless | ventana/DPI, benchmark de la nueva UI |
| Linux ARM64 | check/Clippy; matrix omite runtime Blood | no | enlace y ejecución del nuevo diseño con Blood real |
| Windows x64 | check/Clippy; matrix omite construir DLL Blood | no | enlace/DLL y ejecución del nuevo diseño |
| Windows ARM64 | check/Clippy; matrix omite construir DLL Blood | no | enlace/DLL y ejecución del nuevo diseño |

Los releases de cuatro destinos citados antes son históricos: no se reenlazaron
en esta parte ni se usan para afirmar ejecución de la maqueta cruzada.

### Capturas: guardadas sin abrir

BMP del framebuffer real de la maqueta, no capturas de pantalla del sistema.
Solo se comprobó escritura y tamaño mediante metadatos. No se abrieron ni
analizaron; la revisión visual corresponde al usuario.

| Archivo en docs/capturas/ | Bytes |
|---|---:|
| blood-estudio-1280x720.bmp | 2.764.854 |
| blood-estudio-1600x900.bmp | 4.320.054 |
| blood-login-1280x720.bmp | 2.764.854 |
| blood-lut-1280x720.bmp | 2.764.854 |
| blood-inicio-1280x720.bmp | 2.764.854 |

Regeneración manual:

```bash
cargo test -p liucast-ui export_blood_design_captures_without_opening -- --ignored
```

### Cuota Blood: medida, no cumplida

Nuevo comando reproducible: `cargo run -p xtask -- loc`. Recorre exclusivamente
`crates/` y `blood/`, excluye comentarios/líneas vacías, pruebas, manifiestos,
generados, terceros, ejemplos y symlinks. No inspecciona `.ok`. Es un contador
léxico, no AST; assembly inline pertenece a la línea Rust que lo contiene.
Las cifras no son directamente comparables con scanners históricos distintos.

Rust **68.529**, Blood **302**, Assembly en archivos propios separados **0**:
Blood **0,438756 %**. El **50 % sigue pendiente**, sin relleno ni afirmación de
cumplimiento. La migración modular y nuevas mediciones de rendimiento pertenecen
a la Parte 3; no se iniciaron como sustituto del diseño prioritario.

**Pausa solicitada al entregar la maqueta navegable.** Esperar aprobación del
usuario antes de Parte 2. El producto global y las Partes 2/3 no están terminados.

## 12. Parte 2 aprobada: primer enlace del estudio Blood con el motor

2026-12-30. El usuario aprobó continuar todas las partes. Leídos estado e
historial Git, HANDOFF_OPT y PROGRESO; CLAUDE.md no aparece en proyecto/padre.
Partida limpia en **5dee2b8**, conservando **4913205** como respaldo. No se
abrió `.ok`, no se analizaron imágenes, no se emitió a plataformas externas,
no hubo push ni dependencias nuevas. La aprobación anterior ya no bloquea
la Parte 2: esta entrega es un incremento, no su finalización completa.

### Conectado y probado offline

- El bucle nativo `ui --blood-design` ahora usa UiCore y los workers de captura
  independiente/grabación existentes. No arranca una maqueta aislada ni invoca
  el diseño viejo. PREVIEW funciona sin grabar si hay una captura real activa;
  la prueba de esta parte no abrió una captura física ni una ventana.
- Blood recibe metadatos v3: escenas/nodos reales paginados (2/6 por página),
  selección, capacidades, audio, estado, telemetría, tipos de puertos y enlaces.
  Se eliminaron los nombres y cables de ejemplo de la ruta conectada. El host
  pinta PREVIEW y PROGRAM desde sus buffers independientes y compartidos por
  Arc; no envía píxeles ni secretos a Blood.
- Selección/agregado de fuente Portal, LUT, texto, mezcla de audio y salida
  MKV llegan al grafo editable. ESCALA independiente no existe y está marcado
  deshabilitado. Clic en puertos reales inicia/completa conexiones, incluso
  entre páginas; el motor valida tipos/ciclos. Los cables representan solo
  conexiones reales cuyos extremos están en la página visible.
- CUT publica PREVIEW a PROGRAM. Edición, bypass, deshacer/rehacer y nuevas
  fuentes no cambian PROGRAM antes de CUT. FUNDIDO y CUT durante grabación
  conservan su rechazo explícito; no se simula una transición.
- MIC/MASTER mute y +/- ganancia usan eventos y mezclador existentes; vúmetros
  proceden de niveles del motor, nunca de animaciones aleatorias. SISTEMA sigue
  sin loopback. GRABAR/DETENER llama al worker local Linux; Windows muestra la
  grabación no disponible. Solo la ruta offline y la integración de eventos se
  probaron ahora, no una sesión física iniciada desde el nuevo botón.
- Divisores actualizan y guardan el layout existente; recarga comprobada.
  Ctrl+S guarda, Ctrl+Z/Y historial, b bypass y Supr borrar. Los controles de
  login/stream keys/archivo LUT explican que aún no están conectados y no piden
  ni guardan secretos. EMITIR se bloquea también en el adaptador de eventos.
- Nuevo módulo pequeño `crates/app/src/blood_studio.rs`: traducción de acciones
  y persistencia, sin duplicar lógica del motor. Documentada la frontera v3
  en `docs/blood-rust-boundary.md`; UI vieja retenida hasta paridad completa.

### Evidencia y clasificación

| Estado | Resultado |
|---|---|
| Hecho y probado | `verify` PASS: **634 Rust pasan, 0 fallan, 14 ignoradas**; se conservan todas las anteriores y se añade un benchmark manual |
| Hecho y probado | Blood check/test/lint PASS: **10 pruebas compartidas**, una nueva sobre metadatos truncados/selección inválida sin escrituras |
| Hecho y probado | Regresiones de agregado/LUT, enlace entre páginas, bypass/historial y CUT; persistencia de paneles y mixer; monitores independientes, tipos de puertos y cables del modelo real, efectos fuera del vídeo y almacenamiento compartido |
| Hecho y probado | `matrix` **4/4** check/Clippy estricto; `ui --blood-design --headless`; exportador manual y benchmark release ejecutados explícitamente |
| Hecho sin probar | Ventana nativa, captura/permiso portal y GRABAR/DETENER físicos desde el nuevo diseño; escalado/DPI, cambios PCM desde sus botones y ejecución Windows/ARM64 |
| Pendiente | Parámetros/archivo LUT y widgets en el nuevo inspector, arrastre de nodos, búsqueda textual, CRUD completo de escenas/fuentes, FUNDIDO real/CUT durante grabación, OAuth/llavero y puente audiovisual RTMPS local; QA física/soak y 50 % Blood |

| Plataforma / arquitectura | Compilación comprobada | Ejecución de esta parte | Sin probar |
|---|---|---|---|
| Linux x64 | Binario debug/release de pruebas con Blood real; check/Clippy | Regresiones, headless y benchmark | Captura/grabación desde ventana nativa |
| Linux ARM64 | Check/Clippy; matrix omite runtime Blood | No | Enlace y runtime del nuevo incremento |
| Windows x64 | Check/Clippy; matrix omite construir DLL Blood | No | Enlace/DLL, runtime y captura/grabación |
| Windows ARM64 | Check/Clippy; matrix omite construir DLL Blood | No | Enlace/DLL, runtime y captura/grabación |

La matriz no equivale a ejecución ni a un enlace release de los destinos
cruzados. No se amplían las afirmaciones de plataforma de etapas anteriores.

### Medición release de dibujado, no del pipeline dual

Mismo proceso, resolución 1280x720, 100 frames por renderer y dos buffers de
prueba compartidos 320x180. Orden legacy y después Blood; los layouts difieren.

| Renderer | Media por frame |
|---|---:|
| Estudio legacy | **4,427 ms** |
| Estudio Blood conectado | **1,079 ms** |

RSS antes/después: **49.104 / 53.876 kB**. La subida de 4.772 kB incluye caches
y allocaciones; **no prueba estabilidad ni ausencia de fugas**. No se midió
captura física, upload de ventana, CPU total ni grabación dual en esta prueba.
La media inferior a 33,3 ms no demuestra por sí sola fluidez nativa 30 fps.
Las cifras dual 1080p30 anteriores siguen siendo históricas del motor, no un
benchmark integrado de esta UI.

Reproducción:

```bash
cargo test --release -p liucast-ui benchmark_blood_live_renderer -- --ignored --nocapture
```

### Captura y cuota Blood

`docs/capturas/blood-motor-1280x720.bmp`: **2.764.854 bytes**, framebuffer del
snapshot real del motor sin señal, no una sesión grabando simulada. Solo se
comprobó escritura y tamaño por metadatos; no se abrió ni evaluó. Las cinco
capturas de la maqueta anterior se conservaron.

`cargo run -p xtask -- loc`: Rust **68.966**, Blood **405**, Assembly separado
**0**, Blood **0,583817 %**. Mismo scanner léxico y exclusiones documentadas.
**La cuota del 50 % sigue incumplida**; no se añadió relleno. La modularización
de medios y migración masiva aún no se consideran hechas.

Siguiente incremento: inspector y archivo LUT con errores visibles; luego
configuración OAuth real (requiere aplicaciones de desarrollador registradas)
y credenciales solo en almacén seguro, y RTMPS audiovisual contra servidor
local antes de habilitar EMITIR. El proyecto sigue en curso sin nueva pausa de
aprobación; los controles incompletos y las limitaciones se mantienen explícitos.

## 13. Inspector LUT conectado en la UI Blood

Incremento posterior a `eeca798`, en la misma rama local de respaldo; sin push,
sin nuevas dependencias, sin abrir `.ok`, imágenes ni almacenes de secretos.
`CLAUDE.md` sigue ausente en el proyecto y su directorio padre. Se revisaron
HANDOFF, progreso, estado, historial y diff antes de continuar.

### Hecho y probado

- F4/botón LUT exige seleccionar un nodo LUT. Nuevo modal dibujado en Blood,
  con teclado propio, ruta, errores, intensidad, tetraedral, orden, espacios
  IN/OUT, APPLICAR, QUITAR y CANCELAR. El fondo no recibe clics y, durante
  validación, solo queda habilitado cancelar. A/B continúa deshabilitado:
  `lut_compare` no se consume en el pipeline, no se simula esa función.
- Nuevo módulo Rust pequeño `lut_editor`: escribir no reinicia captura ni
  modifica parámetros. Un único worker valida `.cube` regular UTF-8, hasta
  16 MiB, con el parser real de vídeo. Rechaza `.ok`, enlaces simbólicos,
  archivos inexistentes, extensión incorrecta, exceso de tamaño y errores
  de formato. La ruta admite hasta 512 caracteres; Backspace respeta Unicode.
- Resultado válido publica la ruta como una sola entrada de historial en
  PREVIEW. Deshacer/rehacer conserva PROGRAM. Cancelar descarta resultados
  tardíos; borrar el nodo antes de terminar impide publicarlos. Los ajustes
  y QUITAR son inmediatos en PREVIEW, no se revierten al cerrar el modal.
- Corrección acoplada: el primer ajuste del inspector ahora parte de los
  parámetros publicados del grafo, sin restablecer una LUT existente a defaults.
- Regresión con grafo conectado y plan compilado: editor -> parser ->
  FilterChain transforma RGBA `[10,20,30,255]` en `[30,20,10,255]`; PROGRAM
  queda intacto hasta CUT y después usa la misma LUT. Es procesamiento real
  de un frame de prueba, no captura física ni una imagen analizada.
- Geometría/clics del modal a 1280x720 y 1920x1080; foco de texto, Enter/Esc,
  dígitos y bloqueo de atajos Ctrl/Alt; prueba Blood del mensaje v4 truncado.

### Validación final de este incremento

| Estado | Evidencia |
|---|---|
| Hecho y probado | `cargo run -p xtask -- verify` PASS: **643 Rust pasan, 0 fallan, 14 ignoradas**; fmt, Clippy estricto y self-test PASS |
| Hecho y probado | Blood check/test/lint PASS: **11 pruebas compartidas**, 0 fallos/observaciones; no se borraron ni relajaron pruebas |
| Hecho y probado | `cargo run -p xtask -- matrix` **4/4** check/Clippy; headless y exportador manual ejecutados explícitamente |
| Hecho sin probar | Ventana nativa/DPI, selección de archivos físicos desde ella, captura/grabación de hardware y ejecución cruzada |
| Pendiente | OAuth/llavero y stream keys, RTMPS audiovisual local, A/B, FUNDIDO, búsqueda/arrastre y paridad completa antes de retirar la UI antigua |

La primera ejecución de gates detectó un test de geometría anidado por error
y una aserción Linux compilada en Windows. Se corrigieron la ubicación del
test y el alcance de esa aserción; la prueba de geometría ahora ejecuta un
test registrado y los gates completos se repitieron hasta PASS.

| Plataforma / arquitectura | Compilado/check | Probado en ejecución | Sin probar |
|---|---|---|---|
| Linux x64 | Debug nativo y Blood real; check/Clippy | Pruebas, self-test, headless y exportador | Ventana/captura/grabación física; release de este incremento |
| Linux ARM64 | Check/Clippy de matrix; omite runtime Blood | No | Enlace y runtime |
| Windows x64 | Check/Clippy de matrix; omite construir DLL Blood | No | Enlace/DLL y runtime |
| Windows ARM64 | Check/Clippy de matrix; omite construir DLL Blood | No | Enlace/DLL y runtime |

### Captura, límites y porcentaje

`docs/capturas/blood-lut-editor-1280x720.bmp`: **2.764.854 bytes**, ruta de
ejemplo en el modal del motor sin señal. Se guardó y comprobó solo por
metadatos, sin abrirla. Las capturas anteriores se conservaron.

`cargo run -p xtask -- loc`: Rust **69.353**, Blood **435**, Assembly **0**;
Blood **0,623316 %** con las exclusiones de producción existentes. **50 %
sigue incumplido**. No se añadieron líneas de relleno ni se afirma una
migración del motor que no se ha realizado.

Cancelar no mata el hilo: una lectura de filesystem lento puede seguir
pendiente, pero no se acumulan workers ni se publica su resultado cancelado.
La comprobación de enlaces previa no es una garantía contra carreras de
filesystem. Validar no conserva bytes inmutables: si el archivo cambia o se
borra, el pipeline lo relee y muestra su propio error. No se midió rendimiento
release/dual 1080p30 en este incremento; las cifras anteriores son históricas.

Siguiente: conexión OAuth real y almacén seguro sin secretos en la UI/ABI,
registraciones de desarrollador documentadas y RTMPS audiovisual contra
servidor local. Mantener EMITIR bloqueado hasta disponer de esa evidencia.

## 14. Base OAuth robusta y registros documentados

Incremento posterior a `24f20fd`; rama local existente, sin push. Estado e
historial limpios al empezar; `CLAUDE.md` no existe en proyecto/padre. Se
leyeron HANDOFF y progreso y se contrastaron los contratos OAuth con el codigo
y documentacion oficial actual de Twitch/Google. No se abrieron `.ok`,
imagenes ni almacenes reales; no se efectuaron logins ni emisiones externos.

### Hecho y probado

- Nuevo modulo pequeno `crates/auth/src/callback.rs`: receptor HTTP local
  separado del cliente/proveedor. El receptor existente tenia lectura sin
  limite de memoria, timeout reiniciado tras aceptar y respuestas con longitud
  declarada distinta del cuerpo; ahora admite hasta 8 KiB de cabeceras y un
  deadline total de hasta 300 s, cubriendo accept/read/write.
- API cancelable con AtomicBool; conexiones silenciosas o cabeceras parciales
  no bloquean fuera del deadline. Cancelar durante espera/lectura termina sin
  entregar codigo. API `bind_port` permite un retorno fijo registrado; no
  se asume que Twitch acepte un puerto aleatorio no registrado.
- GET `/callback`, state obligatorio antes de codigo/error; rechazo de
  duplicados, ruta/metodo incorrectos, encoding invalido y codigo vacio/control.
  Las respuestas usan Content-Length calculado y Cache-Control no-store,
  sin eco del codigo. Una peticion invalida termina el intento actual.
- Debug de PKCE oculta verifier. Un fallo HTTP de token ya no imprime el
  cuerpo potencialmente sensible, pero conserva el status de error. Se
  conservan scopes en array (Twitch) o string (Google); tipos invalidos fallan.
- Modal Blood de cuentas: proveedores realmente deshabilitados con `[--]`,
  motivo visible; VOLVER/Esc sigue navegable y el fondo bloqueado. Maqueta v2
  anterior sin motor conserva su comportamiento, no se borra la UI vieja.
- `docs/oauth-setup.md`: registro Twitch Public + PKCE sin client secret,
  retorno fijo propuesto, Google Desktop + PKCE/loopback, scopes minimos y
  verificaciones pendientes. Las fuentes actuales confirman que ambos ofrecen
  un flujo desktop publico; no se declara inviable ni se simula el login.

### Evidencia y estado

| Estado | Resultado |
|---|---|
| Hecho y probado | `verify` PASS: **649 Rust pasan, 0 fallan, 14 ignoradas**; fmt, Clippy y self-test PASS |
| Hecho y probado | Blood check/test/lint: **11 compartidas**, 0 fallos/observaciones |
| Hecho y probado | **18 tests auth** pasan: TCP loopback local, retorno fragmentado y longitud exacta, cancelacion, silencio/exceso de cabeceras, errores privados y scopes reales; test UI de proveedores sin hit activo |
| Hecho y probado | `matrix` **4/4** check/Clippy; headless y exportador ejecutados |
| Hecho sin probar | Navegador/retorno del proveedor real, cuenta autorizada, permisos, TLS OAuth externo, escritura/lectura real de llavero y ventana nativa |
| Pendiente | Conectar intentos/cancelacion/configuracion publica a LOGIN, validacion y renovacion de tokens, persistencia atomica, stream keys y RTMPS audiovisual local |

| Plataforma / arquitectura | Compilado/check | Probado | Sin probar |
|---|---|---|---|
| Linux x64 | Debug y Blood real; check/Clippy | Tests/loopback, self-test, headless/exportador | Login nativo real y release de este incremento |
| Linux ARM64 | Check/Clippy; runtime Blood omitido en matrix | No | Enlace/runtime |
| Windows x64 | Check/Clippy; DLL Blood omitida en matrix | No | Enlace/DLL/runtime |
| Windows ARM64 | Check/Clippy; DLL Blood omitida en matrix | No | Enlace/DLL/runtime |

`docs/capturas/blood-oauth-pendiente-1280x720.bmp`: **2.764.854 bytes**; modal
con login deshabilitado, guardado sin abrir. Se preservaron las capturas previas.
`cargo run -p xtask -- loc`: Rust **69.507**, Blood **435**, Assembly **0**;
Blood **0,621944 %**. El porcentaje baja por la base Rust nueva: **50 % sigue
incumplido**, sin relleno ni afirmaciones de migracion. No hay dependencias nuevas.

Siguiente incremento: orquestacion nativa de un intento OAuth y configuracion
publica de proveedores, reutilizando estos contratos y sin secretos en UI/ABI.
No habilitar LOGIN ni EMITIR por tener solo un contrato de retorno local.

## 15. Intento OAuth conectado desde LOGIN

Incremento posterior a `2d7e5de`, en la rama local existente. Se revisaron
HANDOFF, progreso, estado e historial; `CLAUDE.md` sigue ausente en proyecto y
padre. Sin push, sin abrir `.ok` ni capturas, sin credenciales reales, registros
de aplicaciones, login externo o emisiones durante las pruebas.

### Implementacion y evidencia

- Nuevo modulo `crates/app/src/oauth_session.rs`: un solo worker para navegador,
  PKCE, retorno local y canje/validacion. IDs publicos via
  `ui --blood-design --twitch-client-id ID --youtube-client-id ID`; ausencia
  deshabilita solo ese proveedor. No se aceptan secrets en esas opciones.
- F2 abre cuentas. Blood habilita las acciones del proveedor configurado y las
  bloquea mientras hay un intento pendiente. Esc cancela/cierra; resultados
  cancelados no llegan al almacen y el worker debe terminar antes de otro.
- Twitch Public sin client secret, scope vacio explicito, puerto 53682 y
  `/validate` antes de guardar (Client ID, user_id y vigencia). YouTube Desktop
  con puerto libre, `youtube.readonly` y consulta de canal propio antes de
  guardar. No se piden permisos de emision, chat, correo o acceso offline.
- Tres booleanos de configuracion/ocupacion llegan a Blood (bits 13/14/15),
  no Client IDs, URL, state, verifier, codigo ni tokens. Estado publico
  sanitizado; no se presenta un nombre de cuenta ficticio ni EN VIVO.
- `liucast-auth` valida respuestas de identidad; reutiliza su parser y TLS,
  sin introducir una dependencia de encoding en app ni otro parser.
- Access/refresh se publican juntos en una sola credencial JSON del almacen
  del sistema, no en archivos. La carga mantiene compatibilidad con claves
  separadas existentes si no hay nueva credencial; guardar no las borra.
  Nueva autorizacion sin refresh no mezcla el de otra cuenta. Renovar conserva
  refresh previo cuando el proveedor no lo rota. Fallo de una escritura en
  memoria conserva la pareja anterior y no imprime valores del backend.
- Dependencia opcional solo para abrir navegador en Linux: `gio` de GLib
  (C, >=2.50, LGPL-2.1-or-later, x64/ARM64), justificada/documentada; version
  detectada 2.90.3, sin abrir navegador. Windows usa utilidad del sistema.
  Lanzador con plazo de 10 s y limpieza de su hijo especifico. No se instalaron
  paquetes ni se agregaron crates externos. La grabacion no requiere `gio`.

| Estado | Evidencia |
|---|---|
| Hecho y probado | `verify` PASS: **657 Rust pasan, 0 fallan, 14 ignoradas**; fmt, Clippy estricto y self-test PASS |
| Hecho y probado | Blood check/test/lint: **11 compartidas**, 0 fallos/observaciones |
| Hecho y probado | Cinco pruebas nativas registradas: retorno TCP real con PKCE, rechazo de identidad, limite de un worker, cancelacion sin guardado y publicacion/fallos en memoria sin exito ficticio |
| Hecho y probado | **21 auth tests**: compatibilidad/pareja de credenciales y renovacion sin rotacion; UI prueba habilitacion por proveedor y bloqueo ocupado |
| Hecho y probado | `matrix` **4/4** check/Clippy; headless con IDs de fixture no inicia browser, OAuth, captura ni secretos; exportador manual ejecutado |
| Hecho sin probar | Login con registros/cuentas reales, permisos/rechazos desde navegador, TLS externo, escritura del llavero del OS, ventana nativa y latencia de publicacion |
| Pendiente | Configurar IDs desde un formulario/asistente, renovacion/validacion periodica, desconexion/revocacion y stream keys; RTMPS audiovisual local antes de habilitar EMITIR |

El contrato nativo de pruebas inyecta el navegador y canje con fixtures
identificados; el retorno usa TCP real. No demuestra acceso a Twitch/Google.
Los tokens de fixture solo viven en memoria y nunca en capturas/archivos de
configuracion. La ruta de produccion no tiene opcion de login simulado.
Clippy detecto inicialmente pruebas anidadas; se corrigio su alcance y se
ejecutaron explicitamente los cinco tests antes de repetir todos los gates.

| Plataforma / arquitectura | Compilado/check | Probado | Sin probar |
|---|---|---|---|
| Linux x64 | Debug nativo/Blood real, check/Clippy | Contratos, self-test, headless/exportador | Navegador, cuenta y almacen reales; release |
| Linux ARM64 | Check/Clippy de matrix; runtime Blood omitido | No | Enlace/runtime/login |
| Windows x64 | Check/Clippy; construccion DLL Blood omitida | No | Enlace/DLL/runtime/login |
| Windows ARM64 | Check/Clippy; construccion DLL Blood omitida | No | Enlace/DLL/runtime/login |

### Captura, cuota y limites

`docs/capturas/blood-oauth-configurado-1280x720.bmp`: **2.764.854 bytes**,
controles activados mediante flags publicos de configuracion de prueba; no
una cuenta conectada. Guardada y comprobada solo por metadatos, sin abrir.
Capturas anteriores conservadas.

`cargo run -p xtask -- loc`: Rust **69.912**, Blood **438**, Assembly **0**;
Blood **0,622601 %**. **La cuota de 50 % sigue incumplida**, sin relleno.
No se midio release, dual 1080p30 ni ausencia de fugas en este incremento.

Cancelar no interrumpe un lanzador, DNS o canje TLS en curso: el resultado se
descarta al acabar. La publicacion usa una escritura del almacen en el hilo
UI; su latencia no fue medida. La credencial conjunta evita mezclar dos
escrituras, pero solo se probo su fallo en memoria, no atomicidad del OS.
No hay mantenimiento de sesion ni desconexion nativa todavia; guardar tokens
validados no equivale a una sesion de producto terminada.

Siguiente: configuracion/formulario y mantenimiento de sesion, stream keys
en almacen seguro y RTMPS audiovisual local; mantener EMITIR bloqueado y la
UI antigua disponible hasta paridad completa.

## 16. Configuracion OAuth desde formulario Blood

Continuacion aprobada de `c3a3d54`, en la misma rama local. Estado inicial
limpio; reglas/progreso/historial revisados, `CLAUDE.md` sigue ausente.
Sin push, sin abrir `.ok` ni capturas y sin cuentas, navegador o almacenes
reales durante pruebas.

- Formulario nuevo dibujado por Blood: F2 > CONFIGURAR CLIENT IDS PUBLICOS,
  tambien accesible desde el asistente F1. Los monitores permanecen arriba;
  el modal ocupa el area bajo ellos y bloquea acciones de fondo.
- Dos campos de Client ID publico; clic/Tab cambia foco, Backspace borra,
  VACIAR CAMPO limpia, Enter aplica y Esc cancela. Aplicacion de ambos
  valores validada antes de cambiar configuracion; cancelar conserva los
  anteriores. Vaciar un proveedor deshabilita su boton, no elimina tokens.
- Borrador publico en memoria, fuera del motor, sin escribir archivos ni
  acceder al almacen. Limite exacto
  de 256 caracteres ASCII por campo, rechazo de controles/no ASCII. Configurar
  no abre red, browser ni keyring, ni inicia un worker. Se bloquea mientras
  hay un intento pendiente. Las flags CLI anteriores siguen funcionando.
- Reutiliza etiquetas v4 10/11/12, mutuamente exclusivas con LUT; bit 16 para
  foco Google. Solo IDs publicos llegan como texto, nunca state/verifier,
  codigo o tokens. Eventos de texto no se imprimen en el log UI.
- El formulario captura teclado y rechaza abrir otros modales antes de
  aplicar/cancelar, evitando coexistencia de borradores OAuth/LUT. El texto
  de LOGIN ahora informa correctamente del almacen de tokens del sistema.
- README, guia de registro OAuth y contrato Blood/Rust actualizados. Sin
  dependencias nuevas, sin eliminar ni relajar pruebas. Se actualizaron las
  expectativas exactas del modal LOGIN por su nuevo control funcional.

| Estado | Evidencia |
|---|---|
| Hecho y probado | `verify` PASS: **661 Rust pasan, 0 fallan, 14 ignoradas**; fmt/Clippy/self-test PASS; Blood **11 compartidas**, check/test/lint PASS |
| Hecho y probado | `matrix` **4/4** check/Clippy; no implica runtime ni DLL Windows |
| Hecho y probado | Nuevas regresiones de aplicar/cancelar, limite 256/257, rechazo de caracteres, fallo del segundo campo sin publicacion parcial y PROGRAM inalterado |
| Hecho y probado | Teclado y clics reales de Interaction, textos del command stream Blood, barrera modal y limites geometricos en **1280x720, 1920x1080 y 2560x1440**; los dos comandos de monitor siguen presentes |
| Hecho sin probar | Ventana/escalado nativo real, navegador, cuentas registradas, TLS proveedor y almacenes del sistema; no se midio release |
| Pendiente | Portapapeles y persistencia de IDs publicos; mantenimiento/renovacion/validacion periodica de sesion, desconexion/revocacion, stream keys y RTMPS audiovisual local |

| Plataforma / arquitectura | Compilado/check | Probado | Sin probar |
|---|---|---|---|
| Linux x64 | Debug nativo/Blood real, check/Clippy | Contratos, teclado/clics, render/exportador | Ventana/DPI/login reales; release |
| Linux ARM64 | Check/Clippy; runtime Blood omitido | No | Enlace/runtime/login |
| Windows x64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/login |
| Windows ARM64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/login |

`docs/capturas/blood-oauth-formulario-1280x720.bmp`: **2.764.854 bytes**, IDs
de fixture publicos, no cuenta conectada. Exportada y comprobada solo por
metadatos, sin abrir. Se conservan las capturas historicas.

`cargo run -p xtask -- loc`: Rust **70.049**, Blood **464**, Assembly **0**;
Blood **0,658035 %**. **50 % sigue incumplido**, sin relleno de lineas.
No se hicieron mediciones nuevas de dual 1080p30, memoria o rendimiento.

El formulario solo valida sintaxis publica: no puede distinguir un ID de
un secreto con la misma forma. No pegar secretos; no es un editor seguro de
stream keys. Cancelar/configurar no revoca sesiones existentes. EMITIR sigue
bloqueado. Siguiente: mantenimiento de sesion y claves en almacen seguro,
antes de RTMPS audiovisual local.

## 17. Vigilancia de sesiones OAuth recien autorizadas

Continuacion aprobada de `c93f677`, en la misma rama local; estado inicial
limpio y reglas/progreso/historial revisados. `CLAUDE.md` sigue ausente.
Sin push, sin abrir `.ok` ni imagenes, sin login, navegador, keyring ni
emisiones externos durante las pruebas.

- Nuevo modulo privado `oauth_vigilance.rs`: plazos monotonicos de caducidad
  y comprobacion cada **50 minutos**. Solo un login validado y guardado crea
  sesion en este proceso; no se cargan credenciales al arrancar.
- El resultado conserva la hora del worker, no la de publicacion UI. Se
  descuentan conservadoramente tiempos de canje/validacion; una entrega
  tardia o token vacio/caducado no se publica al almacen.
- La revalidacion usa el unico worker OAuth y consultas de identidad
  existentes, sin browser, refresh grant ni escritura/borrado de credenciales.
  No toca PROGRAM. Caducidad evita iniciar red; fallo o cancelacion retira
  el estado verificado, conserva la credencial y exige reautorizar, sin bucle
  automatico de reintentos.
- Twitch aporta TTL entero positivo representable, que solo acorta el plazo
  anterior; se rechazan fracciones y valores fuera de rango. YouTube conserva
  el plazo del canje; si es desconocido, se exige comprobar de nuevo a los
  50 minutos. Revalidar nunca revive ni extiende un token caducado.
- Flags 17/18 de estado publico muestran **VALIDADA**, no EN VIVO ni permisos
  de emision. Tokens/state/verifier no pasan al snapshot/Blood. Cambiar Client
  ID invalida solo la sesion privada de ese proveedor, no su credencial.
- Si el formulario estaba abierto al comenzar una revision, se puede editar
  pero APLICAR se bloquea hasta acabar/cancelar. Los otros atajos/modal y el
  estado de preview/programa conservan las pruebas previas.
- README, guia OAuth y frontera Blood/Rust actualizados. Sin nuevas
  dependencias ni pruebas borradas/relajadas. Clippy detecto un range loop;
  se corrigio mediante iteracion y se repitieron ambos gates hasta PASS.

| Estado | Evidencia |
|---|---|
| Hecho y probado | `verify` PASS: **668 Rust pasan, 0 fallan, 14 ignoradas**; fmt/Clippy/self-test PASS; Blood **11 compartidas**, check/test/lint PASS |
| Hecho y probado | `matrix` **4/4** check/Clippy, no runtime de plataformas cruzadas |
| Hecho y probado | **13 contratos OAuth del app**: plazos exactos, TTL desconocido/cero/fuera de rango, servidor que acorta vigencia, resultado tardio, worker unico, error/cancelacion sin guardar y credencial en memoria conservada; PROGRAM inalterado |
| Hecho y probado | UI: textos VALIDADA condicionados a flags, EMITIR deshabilitado, aplicar bloqueado durante revision; regresiones de teclado/clic/geometria anteriores pasan |
| Hecho sin probar | Ciclo real de 50 minutos, cuentas/proveedores/TLS externos, navegador, keyring, ventana/DPI nativos y estabilidad/performance release |
| Pendiente | Restauracion y renovacion de tokens, desconexion/revocacion, portapapeles/persistencia de IDs, stream keys y RTMPS audiovisual local |

| Plataforma / arquitectura | Compilado/check | Probado | Sin probar |
|---|---|---|---|
| Linux x64 | Debug/Blood real, check/Clippy | Contratos con reloj adelantado, self-test y render/exportador | Proveedor/ventana reales, soak y release |
| Linux ARM64 | Check/Clippy; runtime Blood omitido | No | Enlace/runtime/login |
| Windows x64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/login |
| Windows ARM64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/login |

`docs/capturas/blood-sesiones-contrato-1280x720.bmp`: **2.764.854 bytes**,
fixtures identificados **CONTRATO LOCAL / NO ES CUENTA REAL**. Exportada y
comprobada solo por metadatos, sin abrir. Capturas historicas conservadas.

`cargo run -p xtask -- loc`: Rust **70.315**, Blood **464**, Assembly **0**;
Blood **0,655562 %**. **El 50 % sigue incumplido**; este incremento de estado
privado en Rust reduce ligeramente la cuota, sin relleno de lineas.

No se midio rendimiento ni memoria; no se afirma dual 1080p30 o ausencia de
fugas. DNS/TLS no tienen cancelacion dura y no hay zeroization de strings.
La escritura de credenciales del login sigue en el hilo UI, sin medir latencia;
la revalidacion no usa ese almacen. VALIDADA significa comprobacion reciente,
no garantia contra una revocacion posterior ni cumplimiento operativo de
Twitch probado. Siguiente: restauracion/renovacion y desconexion segura,
stream keys y RTMPS audiovisual local. EMITIR sigue bloqueado.

## 18. Borrado local OAuth con confirmacion explicita

Continuacion aprobada de `e330c7c`, en la misma rama local. Se revisaron
HANDOFF, progreso, estado e historial; `CLAUDE.md` sigue ausente en proyecto
y padre. Sin push, sin abrir `.ok` ni imagenes, sin navegador, cuentas,
almacenes reales ni emisiones externas durante las pruebas.

- LOGIN ofrece BORRAR TWITCH LOCAL y BORRAR YOUTUBE LOCAL, incluso sin
  Client ID: no consulta el almacen ni inventa que haya una cuenta guardada.
  Blood dibuja una confirmacion nueva bajo ambos monitores, con aviso
  condicional de tokens actuales/legados, irreversibilidad y NO revocacion.
- Solo clic en CONFIRMAR BORRADO LOCAL inicia trabajo. Enter no confirma;
  CANCELAR/Esc antes no borra. El modal bloquea controles y eventos residuales
  del inspector, mantiene el texto del formulario publico y permite cerrar
  la ventana. Se rechaza un 223 sin confirmacion, incluso si llega duplicado.
- Una sola tarea OAuth simultanea para login, revision o borrado, fuera del
  hilo UI. Se reutiliza `OAuthTokenStore::clear`: elimina la credencial
  conjunta y las dos claves legadas del proveedor; no toca stream keys,
  otro proveedor, archivos, PREVIEW ni PROGRAM. TikTok nativo se rechaza.
- Confirmar retira inmediatamente VALIDADA del proveedor. Esc despues no
  cancela el borrado; siempre se procesa su resultado. Reabrir LOGIN informa
  correctamente que Esc no lo cancela, sin prometer deshacer la operacion.
- Las tres eliminaciones no son atomicas: un fallo puede dejar claves
  restantes. Se informa borrado incompleto, sin valores del backend, y exige
  nueva confirmacion para reintentar. Ausencia de claves es idempotente en
  memoria; un fallo no revive la sesion privada ni se presenta como exito.
  Fallo del worker tambien se informa. No hay browser, red ni revocacion.
- README, guia OAuth y frontera Blood/Rust actualizados. Sin nuevas
  dependencias, sin pruebas borradas o relajadas. Las expectativas exactas
  de LOGIN incorporan los dos controles funcionales nuevos.

| Estado | Evidencia |
|---|---|
| Hecho y probado | `verify` PASS: **672 Rust pasan, 0 fallan, 14 ignoradas**; fmt/Clippy/self-test PASS; Blood **11 compartidas** (incluye cache), check/test/lint PASS |
| Hecho y probado | `matrix` **4/4** check/Clippy, no enlace/runtime de plataformas cruzadas |
| Hecho y probado | **16 contratos OAuth del app**, incluidos abrir/cancelar sin borrar, confirmar durante revision, worker unico, duplicados, cancelacion despues de confirmar, eliminacion parcial/reintento e idempotencia; solo memoria/fallos inyectados |
| Hecho y probado | Scope por proveedor: se conservan otra credencial, stream keys, PREVIEW y PROGRAM; errores no muestran el valor privado de fixture |
| Hecho y probado | UI: textos, clics reales de Interaction, Enter/Esc, barrera modal y no interseccion con los dos monitores en **1280x720, 1920x1080 y 2560x1440**, con altura de monitor maxima; confirmar deshabilitado durante trabajo |
| Hecho sin probar | Borrado real con kernel keyring/Credential Manager, permisos/fallos del OS, ventana/DPI nativos y cuentas/proveedores reales |
| Pendiente | Revocacion remota, restauracion/renovacion, portapapeles/persistencia de IDs, stream keys y RTMPS audiovisual local; cuota Blood y mediciones release/soak |

| Plataforma / arquitectura | Compilado/check | Probado | Sin probar |
|---|---|---|---|
| Linux x64 | Debug/Blood real, check/Clippy | Contratos de memoria, teclado/clics, self-test y exportador | Almacen/ventana/proveedor reales y release |
| Linux ARM64 | Check/Clippy; runtime Blood omitido | No | Enlace/runtime/borrado nativo |
| Windows x64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/borrado nativo |
| Windows ARM64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/borrado nativo |

[Captura de confirmacion](docs/capturas/blood-borrado-local-1280x720.bmp):
**2.764.854 bytes**, marcada **CONTRATO LOCAL / SIN CUENTA REAL / SIN BORRADO
REAL**. Exportada y comprobada solo por metadatos, sin abrir. Se preservan
las capturas historicas restaurando exclusivamente reescrituras del exportador.

`cargo run -p xtask -- loc`: Rust **70.450**, Blood **481**, Assembly **0**;
Blood **0,678124 %**, excluyendo pruebas/generados/terceros segun el contador
lexico. **50 % sigue incumplido**, sin relleno de lineas.

No se midieron rendimiento ni memoria; no se afirma dual 1080p30 ni ausencia
de fugas. El almacen no tiene plazo duro ni zeroization garantizada; cerrar
el proceso mientras borra puede dejar una eliminacion parcial. Borrar local
no cierra el navegador, no retira permisos remotos y no autoriza EMITIR.
Siguiente: restauracion/renovacion con contratos de fallo, claves en almacen
seguro y RTMPS audiovisual contra servidor local. EMITIR sigue bloqueado;
la UI antigua se conserva hasta paridad funcional.

## 19. Restauracion OAuth local explicita, sin renovar ni reescribir

- LOGIN incorpora RESTAURAR TWITCH/YOUTUBE (230/231), con Client ID publico
  configurado y sin otro trabajo. No afirma que haya tokens ni lee el almacen
  al abrir el panel o al iniciar el proceso. Mantiene la UI anterior.
- El unico worker OAuth carga la credencial conjunta o legada del proveedor
  y verifica identidad antes de publicar VALIDADA. Reutiliza la validacion
  de revision; no abre navegador, no renueva ni guarda/elimina credenciales.
  La validacion HTTP existente ya rechaza CR/LF/NUL en cabeceras, sin duplicarla.
- Se descarta toda duracion relativa cargada. Twitch proporciona TTL actual,
  con descuento conservador del tiempo de consulta. YouTube solo comprueba
  canal propio: no aporta TTL ni prueba origen del Client ID. Su plazo de
  comprobacion de 50 minutos no garantiza vida restante del token.
- Error, ausencia de credencial, token vacio, cancelacion o resultado tardio
  dejan la sesion sin verificar y conservan el almacen; no hay reintentos
  automaticos. Se preservan otro proveedor, stream keys, PREVIEW y PROGRAM.
  Errores publicos sanitizados; no se publican tokens ni identidad privada.
- Tres regresiones del app y una de UI: almacenamiento conjunto/legado,
  ambos proveedores, ausencia/rechazo/lectura fallida, worker unico,
  cancelacion antes de validar, entrega tardia y ninguna escritura.
  README, guia OAuth y frontera Blood/Rust actualizados; sin dependencias
  nuevas ni pruebas borradas o relajadas.

| Estado | Evidencia |
|---|---|
| Hecho y probado | `verify` PASS: **676 Rust pasan, 0 fallan, 14 ignoradas**; fmt/Clippy/self-test PASS; Blood **11 compartidas** (incluye cache), check/test/lint PASS |
| Hecho y probado | `matrix` **4/4** check/Clippy, no enlace/runtime cruzado |
| Hecho y probado | **19 contratos OAuth del app**; restauracion solo con memoria, identidad de fixture y fallos/bloqueos inyectados, sin cuentas reales |
| Hecho y probado | UI focalizada: **11 pasan, 2 ignoradas**; restauracion con clics de Interaction, textos, habilitacion por proveedor, barrera y posiciones/tamanos en **1280x720, 1920x1080 y 2560x1440**, altura maxima de monitores |
| Hecho y probado | Exportador ejecutado por separado: **1 pasa**; nueva captura guardada sin abrir ni analizar imagenes |
| Hecho sin probar | Lectura/restauracion con kernel keyring o Credential Manager reales, navegador/proveedor/cuenta, ventana y DPI nativos |
| Pendiente | Renovacion, revocacion remota, stream keys y RTMPS audiovisual local; paridad completa de nodos/transiciones, cuota Blood y mediciones release/soak |

| Plataforma / arquitectura | Compilado/check | Probado | Sin probar |
|---|---|---|---|
| Linux x64 | Debug/Blood real, check/Clippy | Contratos de memoria, clics/teclado, self-test y exportador | Almacen/proveedor/ventana reales y release |
| Linux ARM64 | Check/Clippy; runtime Blood omitido | No | Enlace/runtime/restauracion nativa |
| Windows x64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/restauracion nativa |
| Windows ARM64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/restauracion nativa |

[Captura de restauracion](docs/capturas/blood-restauracion-local-1280x720.bmp):
**2.764.854 bytes**, marcada **CONTRATO LOCAL / SIN CUENTAS / TOKENS NO LEIDOS**.
Es un fixture navegable, no evidencia de restauracion real. Solo se comprobo
la exportacion y metadatos; se preservan las capturas historicas restaurando
exclusivamente las reescrituras del exportador.

`cargo run -p xtask -- loc`: Rust **70.532**, Blood **483**, Assembly **0**;
Blood **0,680138 %**, excluyendo pruebas/generados/terceros segun el contador
lexico. **50 % sigue incumplido**, sin relleno de lineas.

No se midieron rendimiento ni memoria: no se afirma dual 1080p30 ni ausencia
de fugas. El almacen y DNS/TLS no tienen interrupcion dura; se descarta su
resultado si fue cancelado. No se garantiza zeroization. No se abrio `.ok`,
ninguna imagen, cuenta ni almacen real; no hubo push ni emision externa.
Siguiente: renovacion con validacion/publicacion segura y contratos de fallo;
stream keys y RTMPS audiovisual contra servidor local antes de habilitar EMITIR.

## 20. RENOVAR explicito, con rotacion y validacion antes de publicar

- LOGIN Blood agrega RENOVAR TWITCH/YOUTUBE (240/241), con Client ID publico
  y sin otro trabajo; explica que requiere refresh token, sin consultar el
  almacen al dibujar ni fingir su presencia. Panel 460x308 debajo del video;
  RESTAURAR, BORRAR y VOLVER se conservan. No se elimina la UI antigua.
- `oauth_renewal.rs` separa grant/rotacion y limites de vigencia del controlador.
  Reutiliza `SystemOAuthClient::refresh` y su politica de conservar el refresh
  cuando falta en la respuesta, sin duplicarla. La respuesta con rotacion
  vacia se rechaza. Solo una tarea para login/revision/restauracion/renovacion
  o borrado; no hay renovacion automatica ni fallback a navegador.
- Se carga la credencial conjunta/legada en el worker, sin reutilizar un TTL
  relativo antiguo. Grant nuevo y validacion de identidad acotan el plazo
  conservadoramente; si ambos omiten TTL permanece desconocido, con revision
  como maximo en 50 minutos. Google nativo solicita `access_type=offline`, sin
  ampliar scopes ni forzar `prompt=consent`; puede no recibir refresh cada vez.
- Una sesion solo se publica tras validacion vigente y guardado de la pareja
  conjunta. Este guardado sigue en el hilo UI como login, con latencia OS no
  medida. Cancelacion/ausencia/rechazo/caducidad previos no solicitan guardado;
  fallo de guardado no publica exito. Atomicidad real del backend sin probar.
- Esc descarta el resultado local, **no revierte grant ni rotacion remota**:
  el refresh conservado puede ser invalidado y exigir OAUTH de nuevo. No se
  promete interrupcion dura de almacen/DNS/TLS. No hay bucles de reintento.
  Se preservan PREVIEW/PROGRAM, stream keys y otra sesion/credencial.
- Cinco regresiones nuevas: tres de limites/rotacion/cancelacion y dos del
  controlador, incluidos ambos proveedores, almacenamiento conjunto/legado,
  rechazo de identidad, error de guardado y publicacion tardia. Se amplian las
  pruebas de UI, PKCE offline y HTTP TCP local (respuesta chunked sin refresh),
  sin borrar ni relajar pruebas. Sin dependencias nuevas.

| Estado | Evidencia |
|---|---|
| Hecho y probado | `verify` PASS: **681 Rust pasan, 0 fallan, 14 ignoradas**; fmt/Clippy/self-test PASS; Blood **11 compartidas** (incluye cache), check/test/lint PASS |
| Hecho y probado | `matrix` **4/4**, check y Clippy estricto; no enlace/runtime cruzado |
| Hecho y probado | **24 contratos OAuth del app** y **1 contrato HTTP TCP local de auth** en el selector focalizado; memoria, identidad de fixture y errores inyectados, sin proveedores reales |
| Hecho y probado | UI focalizada **11 pasan, 2 ignoradas**; 10 hits exactos con ambos IDs, clics 230/231/240/241/VOLVER, texto y barrera; **1280x720, 1920x1080 y 2560x1440**, monitores con altura maxima |
| Hecho y probado | Exportador independiente **1 pasa**; nueva captura guardada sin abrir ni analizar imagenes |
| Hecho sin probar | Grants/rotacion reales con Twitch/Google, consentimiento offline, kernel keyring/Credential Manager, latencia de guardado, ventana y DPI nativos |
| Pendiente | Renovacion automatica, revocacion remota, stream keys y RTMPS audiovisual local; paridad de nodos/transiciones, cuota Blood y optimizacion release/soak |

| Plataforma / arquitectura | Compilado/check | Probado | Sin probar |
|---|---|---|---|
| Linux x64 | Debug/Blood real, check/Clippy | Memoria, HTTP TCP local, UI geometrica y self-test | Proveedor/almacen/ventana reales y release |
| Linux ARM64 | Check/Clippy; runtime Blood omitido | No | Enlace/runtime/renovacion nativa |
| Windows x64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/renovacion nativa |
| Windows ARM64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/renovacion nativa |

[Captura de renovacion](docs/capturas/blood-renovacion-local-1280x720.bmp):
**2.764.854 bytes**, marcada **CONTRATO LOCAL / SIN CUENTAS / SIN RENOVACION REAL**.
Es un fixture navegable, no evidencia de grant real. Solo se comprobaron la
exportacion y metadatos. Se preservan las capturas historicas restaurando
exclusivamente las reescrituras del exportador.

`cargo run -p xtask -- loc`: Rust **70.633**, Blood **485**, Assembly **0**;
Blood **0,681965 %**, excluyendo pruebas/generados/terceros segun el contador
lexico. **50 % sigue incumplido**, sin relleno de lineas.

No hay mediciones nuevas de rendimiento/memoria ni afirmacion de dual 1080p30
estable o ausencia de fugas. No se abrio `.ok`, ninguna imagen, cuenta o almacen
real; no hubo push ni emision externa. No se garantiza zeroization de tokens.
Siguiente: stream keys en almacen seguro y RTMPS audiovisual contra servidor
local antes de habilitar EMITIR; despues paridad de UI y medicion release.

## 21. Claves manuales en Blood, enmascaradas y con guardado fuera de la UI

- F3 abre un formulario Blood independiente para Twitch, YouTube o RTMP
  generico. Solo cruza la frontera el destino, longitud y estado ocupado;
  ninguna clave aparece en etiquetas, snapshots, estado ni capturas.
  Entrada ASCII grafica hasta 4096 caracteres, sin espacios ni controles.
  Tab cambia destino y vacia el borrador; elegir el destino actual lo conserva.
  VACIAR y Esc antes del guardado nunca modifican el almacen.
- `stream_keys.rs` separa borrador, captura de entrada y worker. GUARDAR mueve
  la clave al worker y usa el SecretStore existente con el servicio por defecto
  `org.liucast.LiuCast`, compatible con preflight/record-live. Solo sustituye
  la clave elegida; no lee claves al abrir ni altera OAuth, PREVIEW o PROGRAM.
  Un servicio personalizado de la CLI no se configura desde este formulario.
- Un unico guardado por vez, sin reintentos: durante la escritura se bloquean
  cancelar, editar y duplicar el trabajo. Exito significa guardado local, no
  validacion del proveedor. Error/panic se comunica sin detalles sensibles y
  exige nueva entrada. Cerrar la ventana puede dejar un resultado sin confirmar;
  no se promete rollback, timeout duro del OS ni zeroization de cadenas.
- F3 captura inmediatamente el teclado, incluso antes del siguiente present.
  Se absorben caracteres residuales del mismo lote tras cerrar o rechazar la
  apertura, para que no terminen en inspector ni Client IDs. Se eliminan logs
  de teclas/caracteres privados. Win32 deja el texto a WM_CHAR sin duplicar
  digitos; X11 reutiliza XLookupString para respetar Shift/Lock, sin dependencias.
- Formulario 560x308 debajo de ambos monitores: proveedores, campo enmascarado,
  GUARDAR, VACIAR y VOLVER. Obtener por OAuth y pegar permanecen deshabilitados
  con motivos explicitos: faltan scopes/endpoint y puente del portapapeles.
  EMITIR sigue deshabilitado; no se elimina la interfaz antigua.
- Seis pruebas nuevas: cuatro del controlador, una geometrica y una de teclado.
  Cubren destinos y preservacion de otras credenciales, limites, cambio y
  seleccion repetida de destino, fallos sanitizados, trabajo unico, cancelacion,
  captura residual, posiciones, textos, clics y teclado. Ninguna prueba se borra
  ni relaja. README y contratos OAuth/Blood se actualizan.

| Estado | Evidencia |
|---|---|
| Hecho y probado | `verify` PASS: **687 Rust pasan, 0 fallan, 14 ignoradas**; fmt/Clippy/self-test PASS; Blood **11 compartidas** (incluye cache), check/test/lint PASS |
| Hecho y probado | `matrix` **4/4**, cargo check y Clippy estricto; no enlace/runtime cruzado |
| Hecho y probado | Selector de claves: app **5 pasan**, UI **2 pasan**; contratos nativos **73 pasan, 3 ignoradas**; almacenes en memoria y errores inyectados |
| Hecho y probado | **1280x720, 1920x1080 y 2560x1440**: 7 hits con borrador, 5 vacio, 0 ocupado, barrera modal y dos monitores; exportacion sin abrir imagenes |
| Hecho sin probar | SecretStore del OS, claves/proveedores reales, ventana nativa, Shift/Lock reales y DPI; latencia o interrupcion de escritura |
| Pendiente | Obtener claves por OAuth, portapapeles, RTMPS audiovisual local y EMITIR; paridad de nodos/transiciones, cuota Blood y optimizacion release/soak |

| Plataforma / arquitectura | Compilado/check | Probado | Sin probar |
|---|---|---|---|
| Linux x64 | Debug/Blood real, check/Clippy | Controlador, memoria, geometria/teclado sinteticos y self-test | Almacen/ventana/proveedores reales y release |
| Linux ARM64 | Check/Clippy; runtime Blood omitido | No | Enlace/runtime nativo |
| Windows x64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/WM_CHAR real |
| Windows ARM64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/WM_CHAR real |

[Captura de claves manuales](docs/capturas/blood-claves-manual-1280x720.bmp):
**2.764.854 bytes**, marcada **CONTRATO LOCAL / SIN CLAVE REAL / SIN GUARDADO REAL**.
Es un fixture navegable, no evidencia de escritura real. Solo se verificaron
exportacion y metadatos; se conservan las capturas historicas restaurando
exclusivamente las reescrituras realizadas por el exportador.

`cargo run -p xtask -- loc`: Rust **70.948**, Blood **509**, Assembly **0**;
Blood **0,712316 %**, excluyendo pruebas/generados/terceros segun el contador
lexico. **50 % sigue incumplido**, sin inflar lineas.

Sin nuevas mediciones release o memoria: no se afirma dual 1080p30 estable ni
ausencia de fugas. No se abrio `.ok`, imagenes, cuentas ni almacen real; no hubo
push ni emision externa. Siguiente: RTMPS audiovisual contra servidor local
antes de habilitar EMITIR; despues paridad de UI y mediciones release.

## 22. Ingesta RTMP TCP local y frontera RTMPS fail-closed

- Se reproduce primero el fallo contra un receptor Rust estricto en
  `127.0.0.1`, puerto efimero: C2 no repetia S1 porque el cliente habia incluido
  S0 en sus 1536 bytes. El receptor comprueba ahora C0/C1, S0/S1/S2 y C2.
  Se corrige el handshake simple v3 completo, con version, eco S2 y flush antes
  de leer. No se implementa el handshake complejo Adobe.
- El motor compartido RTMP/RTMPS espera `_result` de connect, solicita
  createStream, valida el ID numerico asignado y espera NetStream.Publish.Start
  en ese stream. No fija ID 1 ni publica exito por haber escrito un comando.
  Sin connect aceptado no envia la clave; sin publish confirmado no envia
  audio/video. Reiniciar handshake/connect invalida el estado anterior.
- Se filtran transacciones/streams ajenos y se rechazan `_error`, IDs invalidos
  y estados de error sin copiar descripciones sensibles del servidor. Cada
  espera admite como maximo 64 mensajes, ademas de los timeouts del transporte;
  no se promete deadline global frente a un peer que gotee bytes. PingRequest
  recibido mediante read_message se responde con PingResponse.
- El sink FLV usa DTS como timestamp AVC y conserva PTS-DTS como composition
  time. El contrato TCP local negocia ID 7 y chunk size 4096; recibe exactamente
  cabeceras avcC/ASC, un paquete H.264 Annex-B convertido a AVCC y uno AAC raw,
  con DTS 20 ms, CTS 20 ms y audio 21 ms. Comprueba tambien bytes_sent.
  **Son fixtures de paquetes: no prueba captura, encoder ni decodificacion.**
- Otro receptor local recibe un ClientHello real de SystemTls y responde HTTP.
  RTMPS falla antes de RTMP/clave, sin datos posteriores en esa conexion;
  EOF o reset del OS son cierres validos. Solo se usan raices publicas del
  sistema y claves de fixture; no cuentas, llaveros ni plataformas reales.
- **Bloqueo RTMPS audiovisual completo:** no existe servidor TLS propio de
  pruebas en el repositorio y SystemTls no expone inyeccion de raices locales.
  No se sustituye TLS por TCP simulado ni se modifica la confianza del sistema.
  EMITIR sigue deshabilitado. No hay prueba positiva de certificado/ingesta TLS.
- Ocho regresiones nuevas: seis del cliente y dos integraciones TCP. Cubren
  fragmentacion, version/eco/truncamiento, rechazo saneado, transacciones ajenas,
  IDs cero/negativo/fraccionario/NaN/infinito/fuera de rango, confirmacion antes
  de media, presupuesto de mensajes, ping, cabeceras A/V y rechazo TLS local.
  La prueba existente del handshake conserva sus assertions y usa respuestas
  validas, en vez de ceros sin S0. No se borra ni relaja ninguna prueba.
  Las integraciones viven en tests/, excluidas del contador de produccion.
  README y HANDOFF se actualizan; no hay dependencias nuevas ni cambios de UI.

| Estado | Evidencia |
|---|---|
| Hecho y probado | `verify` PASS: **695 Rust pasan, 0 fallan, 14 ignoradas**; fmt/Clippy/self-test PASS; Blood **11 compartidas** (incluye cache), check/test/lint PASS |
| Hecho y probado | `matrix` **4/4**, check y Clippy estricto; no enlace/runtime cruzado |
| Hecho y probado | Selector RTMP/transport: **35 pasan** (23 cliente/AMF/chunks, 10 transport, 2 integraciones); sockets TCP loopback reales, sin servicios persistentes |
| Hecho sin probar | RTMPS positivo con certificado confiable, ingestas de proveedores, encoder/captura/decodificacion de este flujo y ventanas nativas |
| Pendiente | Servidor TLS local y confianza aislada de pruebas; ACK/control durante emision sostenida, reconexion A/V y EMITIR; paridad UI, cuota Blood y release/soak |

| Plataforma / arquitectura | Compilado/check | Probado | Sin probar |
|---|---|---|---|
| Linux x64 | Debug/Blood real, check/Clippy | TCP local A/V de fixture, rechazo TLS real y pruebas de cliente | TLS positivo, ingesta/captura real y release |
| Linux ARM64 | Check/Clippy; runtime Blood omitido | No | Enlace/runtime nativo |
| Windows x64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/socket/TLS nativos |
| Windows ARM64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/socket/TLS nativos |

`cargo run -p xtask -- loc`: Rust **71.079**, Blood **509**, Assembly **0**;
Blood **0,711013 %**, excluyendo pruebas/generados/terceros segun el contador
lexico. **50 % sigue incumplido**. El protocolo reutiliza el motor Rust existente;
no se presenta esta correccion como migracion a Blood ni se inflan lineas.

No hay nuevas mediciones de rendimiento/memoria ni afirmacion de dual 1080p30
estable o ausencia de fugas. No se generan capturas porque la UI no cambia;
no se abre ninguna imagen ni `.ok`. Sin push, emision externa, secretos reales,
instalaciones ni modificaciones de confianza del sistema.
Siguiente: servidor RTMPS de pruebas con confianza aislada y flujo A/V positivo
antes de habilitar EMITIR; despues paridad de nodos/transiciones y release.

## 23. Servidor TLS Rust de fixture, con confianza aislada y sesion positiva

- Se agrega un servidor TLS 1.3 bajo tests/support, incluido exclusivamente
  mediante cfg(test). Solo escucha en 127.0.0.1 y puerto efimero, con accept y
  timeouts acotados. No hay servicios persistentes, dependencias nuevas,
  OpenSSL externo, cuentas ni cambios en el almacen de confianza del OS.
- Reutiliza X25519, AES-GCM, SHA/HKDF, framing y certificados P-256 existentes.
  Los helpers X.509 de prueba comparten la construccion DER/firma, sin copiar
  otro motor. Identidades publicas de fixture se generan en memoria; claves
  efimeras y nonces no se imprimen ni escriben. No se guardan PEM ni llaves.
- El servidor negocia TLS 1.3/AES-128-GCM/X25519 y devuelve Certificate,
  CertificateVerify y Finished. El cliente usa el handshake real existente
  con raices explicitas solo dentro del test privado; SystemTls de produccion
  sigue cargando las mismas raices del OS, sin nueva opcion de confianza.
- La sesion positiva valida localhost, la CA de fixture, firma y Finished del
  servidor. El servidor valida a su vez Finished del cliente. Se intercambian
  **22.000 bytes opacos**, en multiples records, con lecturas de 3000 bytes y
  respuesta de 7000 bytes por record; se comprueba eco exacto, ausencia del
  prefijo plano en ciphertext y close_notify. No son paquetes RTMP ni video.
- Rechazos reales en TCP: sin raices, otra CA valida no confiable, hostname
  incorrecto, CertificateVerify alterado y Finished alterado. Un tag AEAD de
  aplicacion corrupto devuelve error y no cambia el buffer de salida; no se
  acepta plaintext de ese record. Se unen todos los threads al terminar.
- La primera ejecucion descubre un fallo del **firmador de pruebas** P-256:
  comparaba arrays de limbs little-endian lexicograficamente, no numericamente.
  Se reutiliza compare, ya usado correctamente por el verificador de produccion,
  para limites de clave/nonce y reduccion r. El nonce de fixture conserva
  aleatoriedad y usa un limb bajo maximal, reproduciendo de forma determinista
  el caso que antes abortaba. No se relajan assertions ni el verificador TLS.
- Cuatro regresiones nuevas, con varias sesiones independientes y dos rondas
  focalizadas consecutivas PASS. README/HANDOFF describen el alcance. No cambia
  la UI ni se genera/abre ninguna captura; no se abre .ok.

| Estado | Evidencia |
|---|---|
| Hecho y probado | `verify` PASS: **699 Rust pasan, 0 fallan, 14 ignoradas**; fmt/Clippy/self-test PASS; Blood **11 compartidas** (incluye cache), check/test/lint PASS |
| Hecho y probado | `matrix` **4/4**, check y Clippy estricto; no enlace/runtime cruzado |
| Hecho y probado | **4 contratos TLS loopback**: sesion confiable, rechazos de CA/hostname, firma/Finished y AEAD; sockets reales, confianza privada del test |
| Hecho sin probar | Sink RtmpsSink con A/V sobre este servidor, interoperabilidad TLS con otro servidor, ingesta de proveedores, captura/encoder/decodificacion y ventanas nativas |
| Pendiente | Compartir el fixture en pruebas de RtmpsSink con confianza aislada y A/V positivo; ACK/reconexion sostenida, EMITIR, paridad UI y release/soak |

| Plataforma / arquitectura | Compilado/check | Probado | Sin probar |
|---|---|---|---|
| Linux x64 | Debug/Blood real, check/Clippy | TLS TCP local con CA explicita, records y casos de rechazo | RTMPS A/V completo, proveedores, UI nativa y release |
| Linux ARM64 | Check/Clippy; runtime Blood omitido | No | Enlace/runtime nativo |
| Windows x64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/socket/TLS nativos |
| Windows ARM64 | Check/Clippy; DLL Blood omitida | No | Enlace/DLL/runtime/socket/TLS nativos |

`cargo run -p xtask -- loc`: Rust **71.080**, Blood **509**, Assembly **0**;
Blood **0,711003 %**, excluyendo pruebas/generados/terceros segun el contador
lexico, no certificacion AST. **50 % sigue incumplido**; el fixture no se cuenta
como migracion productiva a Blood ni se infla el codigo para mejorar la cuota.

No hay nuevas mediciones release/memoria, afirmacion de dual 1080p30 estable o
ausencia de fugas. Sin push, plataformas reales, tokens/claves de usuario,
instalaciones ni cambios de confianza del sistema. EMITIR sigue deshabilitado.
Siguiente: integrar este servidor TLS de pruebas con RtmpsSink y fixtures A/V,
sin bypass de certificados; despues flujo completo local, nodos y release.

## 24. Ingesta RTMPS H.264/AAC de fixture sobre TLS autenticado

- El servidor TLS y los constructores X.509 se comparten desde tests/support,
  con cfg(test) o feature opt-in `liucast-net/test-support`. Transport solo la
  habilita como dev-dependency interna; no se agregan dependencias externas.
  El arbol normal/build de transport no contiene test-support, y net compila
  sin features. SystemTls y las raices de produccion no cambian.
- El conector de fixture admite exclusivamente IP loopback y el puerto previsto,
  con timeout maximo de tres segundos. La identidad valida localhost, las raices
  publicas de prueba solo viven en memoria y no se modifican almacenes del OS.
  Nunca habilitar test-support en produccion: las identidades son inseguras.
- El servidor devuelve un Transport TLS real reutilizable, con autentificacion
  reciproca de Finished, cifrado AEAD, lecturas fragmentadas y close_notify.
  Conserva los cuatro contratos TLS anteriores, incluido eco de 22.000 bytes,
  ausencia del prefijo plano, rechazos de confianza/hostname/firma/Finished y
  buffer intacto ante AEAD corrupto. No se borra ni relaja ninguna assertion.
- RtmpsSink real completa handshake RTMP, connect/createStream/publish e ID 7
  sobre TLS, sin NoTls ni simulacion TCP. El receptor compartido mantiene las
  comprobaciones RTMP anteriores y recibe las cuatro cabeceras/paquetes H.264/AAC:
  avcC, ASC, conversion AnnexB/AVCC, chunks 4096, DTS 20/CTS 20 y audio 21.
  La clave publica de fixture no aparece en ciphertext.
- Otra CA valida no confiable impide Finished/RTMP; el error no muestra la clave.
  Publish rechazado despues de autenticar TLS produce error y cierre sin enviar
  configuracion de chunks, cabeceras ni paquetes A/V. El conector rechaza IP no
  local, nombre DNS y puerto distinto antes de conectar. Se unen todos los threads.
- Cuatro contratos nuevos en transport; sus seis pruebas locales pasan en varias
  rondas, incluidas dos consecutivas finales. La primera ronda detecto un texto
  esperado incorrecto en el test nuevo; se alineo con el error sanitizado existente
  `RTMP publication rejected`, sin cambiar ni relajar el comportamiento.
- El contador lexico excluye tambien los guards exactos de test-support, con
  regresion en el test existente: compartir helpers no cuenta como codigo Blood
  productivo ni mejora artificialmente su cuota.

| Estado | Evidencia |
|---|---|
| Hecho y probado | `verify` PASS en el worktree: **707 Rust pasan, 0 fallan, 14 ignoradas**; fmt/Clippy/self-test PASS; Blood check/test/lint PASS, **14 compartidas** con cache |
| Hecho y probado | `matrix` **4/4**, check y Clippy estricto; no enlace/runtime cruzado |
| Hecho y probado | **6 contratos transport loopback**, incluidos RTMP previo, HTTP plano, RTMPS positivo, CA no confiable, publish rechazado y conector acotado; **4 contratos TLS previos** conservados |
| Hecho sin probar | Captura/encoder/decodificacion de estos fixtures, interoperabilidad con otro servidor TLS/RTMP, proveedores y ventanas nativas |
| Pendiente | Puente paquetes UI/transporte, ACK/control y reconexion sostenida antes de EMITIR; paridad de nodos/transiciones, release/soak y migracion Blood |

`cargo run -p xtask -- loc` en el worktree verificado: Rust **71.176**, Blood
**550**, Assembly **0**; Blood **0,766807 %**. **50 % sigue incumplido**.
Es conteo lexico, no certificacion AST; excluye pruebas, generados, terceros y
helpers de test-support. Hay cambios adicionales del motor Blood y su adaptador,
ajenos a este incremento, preservados sin incluirlos en el commit RTMPS. Estas
cifras y los totales de QA corresponden al worktree combinado, no solo al commit.
El primer verify detecto formato pendiente en esos cambios; rustfmt lo normalizo
sin cambios de comportamiento y verify/matrix se repitieron con resultado PASS.

Linux x64 ejecuta sockets/TLS/Rust/Blood locales. Linux ARM64 y Windows x64/ARM64
solo check/Clippy; runtime Blood no host y DLL Windows omitidos. No hay nuevas
mediciones release/memoria ni evidencia de dual 1080p30 estable o ausencia de fugas.
La UI no cambia en este incremento: no se generan ni abren capturas. Sin .ok,
push, emision externa, secretos reales, instalaciones ni confianza productiva nueva.
EMITIR sigue deshabilitado. Siguiente: flujo local sostenido/control/ACK y puente
UI antes de activar emision, despues paridad y optimizacion medida.

## 25. Ventanas ACK y control durante lecturas RTMP/RTMPS

- Se separa el transporte de control RTMP en un modulo pequeno: conserva el
  writer y contabiliza bytes recibidos con u64, sin copiar el motor de red ni
  agregar dependencias. ACK usa secuencia big-endian modulo 2^32, stream 0 y
  chunk stream 2, con el mismo tamano de chunk que el resto de mensajes.
- La contabilizacion incluye headers, continuaciones y payload RTMP; excluye
  handshake y framing/ciphertext TLS. Handshake reinicia decoder, writer,
  ventana y contadores para no arrastrar el estado de una conexion anterior.
- Window Acknowledgement Size exige stream 0, cuatro bytes y valor no cero.
  PingRequest exige stream 0 y seis bytes; PingResponse conserva el timestamp
  recibido. Los errores son estaticos/sanitizados, sin eco del payload o clave.
- El ACK se envia al alcanzar la ventana **dentro de Transport::read**, incluso
  antes de completar un mensaje: esperar al final puede bloquear al peer que
  no manda mas bytes hasta recibir confirmacion. Se hace flush y solo se marca
  acknowledged despues de escribir correctamente. El fallo de escritura se
  propaga; no hay fallback plano ni falsa confirmacion.
- El servidor TLS real anuncia ventana 16 y espera ACK 16; envia un mensaje
  AMF0 de 320 bytes en **20 fragmentos de 16**, esperando cada ACK antes de
  continuar. Las secuencias exactas terminan en 336; PING exige ACK 354 y PONG
  con timestamp 123. Al ampliar la ventana se verifica ACK 370 bajo la anterior.
  Solo entonces acepta connect/createStream/publish y los mismos cuatro
  headers/paquetes H.264/AAC. Todos los asserts previos se conservan.
- Cuatro regresiones nuevas: wrap u32/reset, escritura ACK fallida, controles
  malformados sin eco, y negociacion RTMPS que espera ACK a mitad del mensaje.
  El ultimo contrato pasa en dos rondas finales consecutivas, ademas del suite.

| Estado | Evidencia |
|---|---|
| Hecho y probado | `verify` PASS en el worktree: **711 Rust pasan, 0 fallan, 14 ignoradas**; fmt/Clippy/self-test PASS; Blood check/test/lint PASS, **21 compartidas** con cache |
| Hecho y probado | `matrix` **4/4**, check y Clippy estricto, no enlace/runtime cruzado |
| Hecho y probado | **26 tests RTMP**, **10 unitarios transport** y **7 contratos loopback transport**; control ACK/PING sobre TLS autenticado |
| Hecho sin probar | Interoperabilidad con otro ingest, captura/encoder/decodificacion, proveedores, ventanas nativas y rendimiento del nuevo control |
| Pendiente | Polling incremental/timeout seguro durante publicacion, Peer Bandwidth/backpressure, reconexion sostenida, puente UI, paridad de nodos/transiciones y release/soak |

`cargo run -p xtask -- loc` en el worktree verificado: Rust **71.280**, Blood
**559**, Assembly **0**, Blood **0,778129 %**. **50 % sigue incumplido**;
conteo lexico sin pruebas/generados/terceros, no certificacion AST. El incremento
de Blood procede de cambios adicionales ajenos a este paso, preservados fuera
del commit de control. Cifras y QA reflejan el worktree combinado.

ACK/PING solo progresan cuando se lee: RtmpsSink aun no drena controles en
publicacion ni mientras esta inactivo. No se agrega polling con timeout porque
read_exact/decoder no conservan todos los fragmentos RTMP ante un timeout;
primero requiere un contrato incremental y su regresion. No se declara soporte
completo de Peer Bandwidth, reconexion ni flujo sostenido. EMITIR sigue bloqueado.
Linux x64 ejecuta las pruebas; ARM64 Linux y Windows x64/ARM64 solo check/Clippy,
con runtime Blood no host/DLL Windows omitidos. Sin nuevas mediciones release,
promesa de dual 1080p30 o ausencia de fugas. No se generan ni abren capturas;
la UI no se modifica en este incremento. Sin .ok, push, emision externa, secretos
reales, instalaciones ni cambios de confianza. Siguiente: decoder incremental
y polling seguro antes del puente UI/transporte y la prueba sostenida local.
