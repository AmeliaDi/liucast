# Fase 1: núcleo DAG y frontera OBS

## Auditoría y decisión

Revisión: [`4881c23ed4f5b3968c72283ee08e4f8f26021a70`](https://github.com/obs-rust/obs-studio/tree/4881c23ed4f5b3968c72283ee08e4f8f26021a70).
El [`Cargo.toml` raíz](https://github.com/obs-rust/obs-studio/blob/4881c23ed4f5b3968c72283ee08e4f8f26021a70/Cargo.toml)
describe una `staticlib` Rust enlazada por `libobs`; no es el producto completo.
[`libobs/CMakeLists.txt`](https://github.com/obs-rust/obs-studio/blob/4881c23ed4f5b3968c72283ee08e4f8f26021a70/libobs/CMakeLists.txt)
compila el target híbrido con objetos nativos y exige FFmpeg 8.0. Desactivar
`ENABLE_FRONTEND` elimina Qt, no C/C++ ni FFmpeg. No se necesita demostrar una
dependencia de GStreamer o GTK para descartar `libobs`: C/C++ ya incumple la
restricción. La auditoría es de fuentes y manifiestos, no una certificación
binaria de todas las combinaciones de plugins o arquitecturas.

| Componente upstream | Decisión |
|---|---|
| `rust/obs-scene`, `rust/obs-source` | Referencia para orden de capas, transformaciones y semántica de escenas. `obs-scene` depende de `obs-core`, `obs-graphics` y `obs-source`; no enlazar. |
| `rust/obs-graphics`, `rust/obs-media-io` | Referencia para convenciones de color/reloj y casos de paridad. Ambos declaran `libc`; gráficos tiene puntos de integración ABI y media incluye dependencias de prueba del oráculo C. No incorporar kernels. |
| `rust/obs-output`, `plugins/obs-transitions`, `plugins/obs-ffmpeg` | Referencia de comportamiento, sin reutilizar código o binarios dentro de LiuCast. |
| Colecciones de escenas | Único candidato para un adaptador externo: traducir declarativamente escenas, referencias y transformaciones conocidas; rechazar tipos desconocidos, no cargar plugins ni ejecutar scripts. |

El manifiesto upstream declara `GPL-2.0-or-later` para sus crates; no se copia
código ni se distribuye OBS. Una eventual distribución del proceso separado
requiere revisar licencias por archivo/plugin y sus obligaciones por separado.
La separación de procesos no se usa como sustituto de esa revisión.

`liucast-graph/obs-sidecar`, apagada por defecto, expone solamente el contrato
de importación v1. Ningún target agrega `libobs`, GTK, GStreamer o FFmpeg al
enlace. Fallos de versión, tamaño o grafo se devuelven al llamador. Un transporte
futuro debe usar un proceso no privilegiado, sin plugins ni acceso a red,
colecciones saneadas (sin credenciales/rutas de plugins), límite de 1 MiB por
mensaje antes de reservar y plazo exigido por el host. **No se incluye ni se
lanza un ejecutable OBS.** Captura, mezcla, sincronía, GPU, codecs, replay, MKV,
bloqueo RAW, red y TLS 1.3 permanecen nativos. Las API de sistema permitidas
por HAL no son dependencias de OBS.

## Núcleo y contrato

- `Graph::validate` conserva validación de proyectos, formatos, degradación y
  feedback explícito de control. La ordenación principal pasa a Blood, con
  fallback Rust advertido solo si falta el runtime. El DAG estricto de streams
  `realtime::Plan` requiere Blood, no admite feedback interframe implícito.
- IDs estables `(ruta de instancia, ID local)`; las escenas expandidas forman
  un DAG global y un ciclo entre escenas también se rechaza. `realtime::macros`
  instancia definiciones reutilizables y anidadas en el hilo de control. Sus
  puertos tienen clase multimedia y número público; cada instancia tiene una
  ruta propia y sus salidas se pueden inspeccionar sin llamar al backend.
  Blood valida cada conexión y los ciclos del grafo expandido; Rust rechaza
  referencias recursivas a plantillas. El editor aún no persiste ni instancia
  estas definiciones.
- `realtime::macros::Archive` guarda el árbol raíz y la biblioteca de macros
  tipadas con la cabecera `LIUCAST-TYPED-DAG 1` y JSON. Conserva IDs, instancias,
  canales del mezclador y puertos públicos; al cargar, Blood valida el plan
  expandido. Blood también comprueba que las dependencias entre definiciones
  sean acíclicas, aunque no estén instanciadas. La ABI v43 calcula el tamaño
  expandido antes de materializar el grafo: cuenta cada instancia por separado
  y limita cuerpos, nodos, cables y profundidad. No se admiten referencias a
  definiciones ausentes. El cableado multimedia se valida al instanciar cada
  definición. `liucast graph validate PATH`
  reconoce el formato; no es una ampliación del `.lcg` de Studio.
- Blood valida clases/ocupación de puertos y ordena por el menor índice listo
  (`O(E + V log V)`). Rust enlaza índices de pasos en orden de puerto y ejecuta
  cada paso una vez por tick; el fan-out reutiliza el mismo resultado. El tick
  no reserva memoria, no toma locks y no hace I/O por sí mismo. `Backend` debe
  respetar esa restricción y usar handles con reciclaje acotado. No se promete
  identidad bit a bit entre GPUs distintas.
- `Prepared` reserva slots y diagnósticos fuera del hilo de frames. La
  inspección de una salida o de una entrada conectada devuelve el handle ya
  calculado, sin reevaluar nodos. El bypass manual y el automático comparten
  la ruta seca que autoriza Blood; sin ella se suprime el resultado y se omiten
  los consumidores que necesitan esa entrada. La máscara, la llave y la
  codificación no tienen ruta seca en el plan genérico.
- `live_plan` publica candidatos validados al comienzo de un tick. Solo
  admite un candidato pendiente y conserva el plan retirado para que el
  control lo libere. El intercambio es SPSC y no usa mutex, E/S ni el heap
  durante el tick. Un cambio rechazado mantiene el plan activo. El plan no
  administra el estado del backend: sus recursos y superficies deben
  prepararse por separado. Cambiar inspección o bypass no exige recompilar
  la topología. `Plan::rewire` usa Blood (ABI v38) para validar tipos y rechazar
  destinos duplicados en el lote antes de decidir si no hay cambios, si se
  puede reutilizar la precedencia actual o si hay que recompilar. El ABI recibe
  opcodes y slots del plan existente; no recibe frames ni recursos. Solo una
  recompilación recorre todas las aristas y comprueba ciclos. El rechazo no
  altera el candidato.
  `Prepared::rewire` conserva el bypass por nodo y vuelve a resolver la
  inspección al cambiar el productor de una entrada. La adopción sigue siendo
  al comienzo del frame. Studio todavía recompila su cadena RGB al editar
  conexiones; no usa este cambio incremental en la grabación real.
- Al conectar en Studio, Blood (ABI v39) comprueba si el destino ya alcanza
  al origen. Examina solo cables del mismo frame, sin feedback de control,
  y no recompila la topología. Los errores se devuelven al editor sin agregar
  el cable; el recorrido Rust queda como respaldo si falta el runtime Blood.
- PREVIEW y PROGRAM resuelven la ruta primaria de vídeo en una llamada Blood
  por salida (ABI v40). Blood sigue los productores de la conexión principal
  en orden inverso y solo acepta una fuente elegible de esa misma ruta.
  PREVIEW limita la elegibilidad a la fuente capturada si está fijada.
- Blood (ABI v41) decide qué solicitudes de bypass son elegibles antes de
  resolver conexiones. Excluye fuentes sin entradas, salidas, nodos silenciados,
  fuera de solo o no disponibles. El contrato de conversión de puertos no cambia.
- Blood (ABI v42) selecciona las salidas explícitas de Studio por ID estable;
  si no hay salidas declaradas, selecciona los nodos sin cables salientes del
  mismo frame. Los cables de feedback no cuentan para esta decisión.
- La llave integrada `KeyAlpha` conserva el vídeo de entrada si falla antes
  de escribir el frame. PREVIEW indica degradación y la salida omite la
  composición alfa de esa llave hasta que vuelva a funcionar. Los nodos que
  producen máscaras no sustituyen su salida por vídeo. Con captura BGRX/RGBX
  la llave escribe alfa sobre el mismo buffer y actualiza su formato sin
  copiar ni reservar otro frame. Después de la inspección del nodo, la
  composición final sobre negro reutiliza ese mismo buffer y conserva el
  stride de captura.
- `FrameMailbox` admite 2/3 handles crudos. Devuelve `Evicted` al saturarse,
  `Busy` ante contención y `Poisoned` ante fallo; usa `try_lock`, no es una
  cola lock-free. Para GPU, el backend conserva propiedad/fences hasta que
  la superficie pueda reutilizarse; nunca espera el fence en el hilo de frames.
- `GpuTransition` consume dos vídeos; `Replay` consume audio/vídeo codificados;
  `Muxer` solo acepta esos flujos y `Output` solo paquetes multiplexados.
  `DropOldest` del worker de stream publica el hueco bajo el mismo lock que
  la expulsión: se descarta hasta un keyframe válido y entregado. No usar el
  mailbox de frames crudos para paquetes interframe ni grabación sin pérdidas.
- Los tipos incluyen transformaciones, filtros, LUT 1D/3D, chroma/luma,
  máscara, mezcla con hasta ocho entradas y cantidad explícita de canales,
  bus, codificadores, muxer y salida. Las clases de puerto no convierten
  automáticamente formatos, layouts de canales ni tasas; el backend debe
  validarlos/adaptarlos al preparar recursos. Hay parser LUT, keyer, mixer y
  replay nativos que pueden reutilizarse. La grabación y la previsualización
  ejecutan su subcadena RGB mediante el plan Blood: fuente prestada, llave
  fusionada chroma/luma (salida alfa) y LUT 1D/3D, en ese orden. Se compila
  al preparar la cadena; los frames no cruzan el ABI. Se mantiene el orden
  de efectos y el comportamiento para formatos planares. El plan de audio
  se compila antes de iniciar los workers: fuente PCM, mezclador multicanal
  y bus PCM. Reutiliza el mezclador, resampler y DSP del pipeline (hasta
  ocho canales por fuente); no añade dispositivos de captura ni un mapeo
  surround nuevo. Codificación, muxer y captura conservan su ruta, y no se
  añade un backend GPU.
- La subcadena RGB de grabación y preview usa `Prepared` para no perder la
  llave cuando falla una LUT en ejecución. Las miniaturas del preview se
  toman de la propia subcadena RGB, que modifica un frame en sitio y no es
  un backend de fan-out general. El preview independiente adopta ediciones
  RGB al inicio del frame sin reabrir la fuente: un worker prepara LUT y plan,
  y rechaza cambios inválidos sin retirar la última cadena. Durante la
  grabación Linux, CUT también puede sustituir la subcadena RGB de PROGRAM
  entre frames, conservando encoder, captura, bindings de widgets y ramas
  de grabación. Se rechazan cambios de color o efectos que requieran recrear
  el encoder. Las miniaturas del
  preview siguen usando `try_lock`; no son parte del contrato RT del plan.

ABI `liucast_blood_dag_order_v1`, metadatos `u32` prestados:

| Mensaje | Palabras |
|---|---|
| v1, topología | `[1, nodos, (origen, destino)...]` |
| v2, topología tipada | `[2, nodos, op[nodos], (origen, destino, puerto)...]` |
| Respuesta v1/v2 | `[1, orden[nodos]]`, solo al completar |
| v31, plan con degradación | `[31, nodos, op[nodos], (origen, destino, puerto)...]` |
| Respuesta v31 | `[31, orden[nodos], slots[nodos × 8], meta[nodos]]` |
| v32, validación de reemplazos | `[32, (op_origen, op_destino, puerto)...]` |
| Respuesta v32 | `[32]`, solo si todos los puertos son compatibles |
| v33, alcance de solo | `[33, nodos, solo[nodos], (origen, destino)...]` |
| Respuesta v33 | `[33, orden[nodos], alcance[nodos]]`; ancestros y descendientes de las semillas originales |
| v34, dependencias por salida | `[34, nodos, salidas, slot[salidas], (origen, destino)...]` |
| Respuesta v34 | `[34, máscara[nodos]]`; cada bit identifica una salida del lote |
| v35, degradación de Studio | `[35, nodos, (flags, entradas_requeridas, dependencias...) por nodo]`, en orden topológico |
| Respuesta v35 | `[35, estado[nodos]]`; `0–4`: activo, silenciado, fuera de solo, transparente, no disponible; `5 + índice`: primera dependencia bloqueante |
| v36, ruta de PREVIEW | `[36, origen, destino, productor_principal[nodos]]`; slots topológicos; `0xffffffff` si no hay productor |
| Respuesta v36 | `[36, longitud, ruta...]`; extremos incluidos, longitud cero si no conecta |
| v37, selección RGB | `[37, clase_etapa...]`; `0–3`: otra, LUT, llave, color |
| Respuesta v37 | `[37, lut, llave, color, lut_primero]`; último slot de cada clase o `0xffffffff` si falta |

Studio envía lotes de hasta 32 salidas a v34. Blood propaga las máscaras
hacia los productores en una sola pasada por lote, en orden topológico
inverso. El host excluye aristas de feedback. Los proyectos con más salidas
se dividen en lotes sin cambiar el orden publicado de las ramas.

En v35 Rust resuelve las conversiones y los cables a través de los nodos en
bypass. Blood decide qué nodos se evalúan y cuál es la primera dependencia
requerida que falla. El bit 31 de una dependencia indica un bypass sin ruta
compatible e identifica al origen original; en los demás casos el slot
identifica al productor resuelto. Las entradas opcionales no propagan la
degradación. Si Blood no está disponible, Studio usa el cálculo local de respaldo.

Cada `meta` tiene clase de salida en el byte bajo y `puerto seco + 1` en el
segundo byte (`0` significa que no hay bypass). Los slots sobrantes valen
`0xffffffff`. El mensaje v9 sin `meta` sigue disponible.
Los opcodes 28–33 representan puertos de macro, con una entrada y una salida
de la misma clase: vídeo, audio, matte, vídeo codificado, audio codificado y
multiplexado, respectivamente. No convierten formatos ni tipos. Cada puerto
consume un slot del plan; los límites globales también cuentan estos slots.

Límites: 4096 nodos, 65536 aristas. Estados: `0` OK, `1` forma/tamaño,
`2` límites/versionado, `3` ciclo, `4` puertos. En Rust se verifica el trap,
la permutación y cada precedencia antes de aceptar el resultado. No cruzan
buffers de medios ni recursos de SO. El prefijo `_v1` versiona la exportación,
no el esquema del mensaje.

**Cuota de Blood:** todo el algoritmo de ordenación y comprobación de puertos
del plan nuevo está en Blood. Esto no implica un 50% del código de LiuCast ni
un 50% de todo el parche; no se declara cumplido ese requisito global.

## Aplicación y verificación

Los parches separados parten del commit `015a530704a985c2d4d11bcc631fc49f690fe3da`.
Orden: `01-blood.patch` (paquete, algoritmo y exportaciones),
`02-host.patch` (FFI, grafo, sidecar y recuperación del stream),
`03-docs.patch` (auditoría y contratos) y `04-live-filters.patch` (integración
RGB en vivo y prueba de regresión), y `05-live-audio.patch` (bus y mezcla PCM).
Se aplican desde la raíz con
`git apply`, en ese orden; no reaplicarlos al árbol que ya contiene los cambios.

```sh
cargo test -p liucast-graph --features obs-sidecar -p liucast-stream -p liucast-replay --lib
cargo test -p liucast-app record_live::tests -- --test-threads=1
cargo run -p xtask -- verify
cargo run -p xtask -- matrix
cargo run -p xtask -- windows-dll --target x86_64-pc-windows-msvc
cargo run -p xtask -- windows-dll --target aarch64-pc-windows-msvc
```

`matrix` comprueba tipos y Clippy, no ejecuta binarios cruzados. El comando
`windows-dll` comprueba enlace y exportaciones PE, no ejecución en Windows.
