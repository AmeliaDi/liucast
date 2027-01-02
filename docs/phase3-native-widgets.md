# Widgets nativos y recuperación

## Configuración local

```bash
liucast graph preset local-mkv-1min --output graph.lcg
```

Guardar como `widgets.json`:

```json
{
  "schema_version": 1,
  "theme": {"foreground": "#ffffff", "background": "#101010", "accent": "#2299ff"},
  "nodes": [{"node": 5, "kind": "label", "x": 16, "y": 16, "width": 200, "text": "LiuCast"}]
}
```

Guardar como `events.json`:

```json
{
  "schema_version": 1,
  "events": [{"sequence": 1, "kind": "label", "node": 5, "text": "En directo"}]
}
```

```bash
liucast preflight --profile widgets --graph graph.lcg --widgets widgets.json --widget-events events.json
liucast preflight --profile assets --lut grade.cube
liucast record-live --graph graph.lcg --widgets widgets.json --widget-events events.json --output live.mkv
```

El perfil contiene hasta 16 nodos únicos, con posición en píxeles y ancho de 32 a 512 px. El tipo debe coincidir con el nodo del grafo: `chat` muestra los últimos cuatro mensajes, `alert` requiere `ttl_ms` (500–30 000) y se desvanece durante los últimos 400 ms, `goal` requiere `target`, `label` acepta texto dinámico y `overlay` dibuja texto fijo. `label` y `overlay` usan un nodo `Text`; `goal` usa `Donation` o `Metrics`. El tema aplica a todo el perfil.

El feed conserva hasta 256 eventos: `chat` y `alert` llevan `text`; `label` lleva `node` y `text`; `value` lleva `node` y `value`. Los textos tienen un máximo de 240 bytes. Cada archivo tiene un límite de 128 KiB. Publicar mediante reemplazo atómico, conservando secuencias estrictamente crecientes. Los lectores lentos pueden perder eventos ya expulsados de la ventana. `liucast chat --platform twitch --user LOGIN --channel CANAL --widget-events events.json` o `liucast chat --platform youtube --live-chat-id ID --widget-events events.json` generan el mismo formato. Usar **un solo escritor** por feed; la integración no agrega conectores simultáneos en un mismo archivo.

## Aislamiento y recuperación

- Un worker de Linux lee, valida y rasteriza a 20 Hz. El hilo de vídeo toma un snapshot sin esperar y lo descarta si caduca. Un JSON inválido conserva el último perfil o estado válido; una alerta caduca según el reloj local.
- Los puertos Overlay de las salidas `4` y `6` aceptan una fuente o un subgrafo. `widget:stack` combina `bottom` (0) y `top` (1); `widget:effect` recibe `overlay` (0), una máscara alfa opcional (1) y reenvía por la salida 0. Un puerto de salida puede alimentar varios consumidores; no modifica las capas compartidas. Las coordenadas son las del frame de captura, antes de generar el canvas vertical. Se usan hasta 32 nodos y 16 capas por salida, en RGB empaquetado de 4 bytes por píxel. Cuando una pila se satura conserva las primeras 16 capas, en orden de abajo a arriba.
- Un nodo Effect puede declarar `shader` (por ejemplo, `invert;gray;opacity 192`). `shader_language` acepta `liucast` (predeterminado), `wgsl` o `glsl`. Los dos últimos aceptan solo las funciones de color que se indican abajo; se traducen a operaciones de Blood en CPU, no se compilan en el driver. El límite es de 256 bytes y 8 instrucciones, sin bucles, acceso a memoria del host ni llamadas externas. `preflight --profile widgets` rechaza shaders inválidos de las ramas activas; en vivo se omite el shader sin desactivar la máscara.

```wgsl
fn shade(p: vec4f) -> vec4f { return p.bgra; }
```

```glsl
vec4 shade(vec4 p) { return vec4(vec3(1.0) - p.rgb, p.a); }
```

Ambos formatos admiten identidad (`return p;`), intercambio rojo/azul (`return p.bgra;`) e inversión del RGB sin tocar alfa (en WGSL: `return vec4f(vec3f(1.0) - p.rgb, p.a);`). No se aceptan módulos generales de WGSL/GLSL ni HTML.
- Los transportes externos descartan audio y vídeo delta tras una interrupción hasta recuperar un keyframe válido. Los reintentos son por salida, con backoff acotado; un fallo fatal de reconexión requiere reconexión manual. No se relajan TLS ni el bloqueo de RAW externo.
- Una LUT del grafo inválida se omite con diagnóstico. La opción explícita `--lut` y el perfil offline `assets` rechazan LUTs inválidas.
- `--fallback-device /dev/dri/renderD129` prepara un segundo encoder VA-API en Linux. Tras un error de codificación, solo se adopta si inicia con IDR, SPS/PPS y la misma configuración de decodificación H.264. No cubre bloqueo del driver, fallo de captura ni cambios que requieren un nuevo segmento.

`xtask verify` comprueba el host; `xtask matrix` comprueba la compilación y Clippy en Linux y Windows, x64 y ARM64. La matriz no sustituye las pruebas de ejecución ni certifica pérdida física de GPU, captura o codificación en otros equipos.

## Simulcast y pruebas de resiliencia

Guardar las dos claves en el llavero con `liucast platform save-key --platform twitch --stream-key-stdin` y repetir con `youtube`. En Linux, iniciar `liucast record-live --simulcast --output live.mkv` con captura real y AAC-LC. El grabador comparte el H.264/AAC del canvas horizontal con dos workers RTMPS separados; no abre RTMP plano. Cada uno publica sus propios contadores de entrega, descartes y reconexión. La grabación y la entrega a un destino sano pueden continuar si el otro falla. No se usan claves de producción en las pruebas.

Para una sesión de aceptación con canales de prueba, añadir `--require-simulcast-delivery`. El comando finaliza y valida el MKV local antes de comprobar que cada worker escribió al menos un paquete de audio y uno de vídeo en la misma conexión, sin sumar paquetes de conexiones distintas. Si falla la comprobación, muestra la ruta del MKV conservado y no imprime `record-live: ok`. La evidencia confirma escrituras por RTMPS, no la reproducción ni la superposición en ambos servicios; comprobar en sus paneles que recibieron vídeo y audio simultáneamente.

```bash
cargo test --locked -p liucast-app --bin liucast injected_gpu_loss
cargo test --locked -p liucast-transport --test rtmp_loopback shared_encoded_packets
cargo test --locked -p liucast-transport --test rtmp_loopback native_h264_and -- --ignored
cargo run --locked -p liucast-app -- runtime-test
# Requiere dos render nodes físicos distintos y un archivo nuevo:
cargo run --locked -p liucast-app -- gpu-recovery-test /dev/dri/renderD128 /dev/dri/renderD129 recovery.mkv
ffmpeg -v error -xerror -i recovery.mkv -fps_mode passthrough -f null -
```

La prueba unitaria usa sesiones falsas. `gpu-recovery-test` usa dos encoders VA-API reales, captura sintética y ninguna salida de red. Por defecto inyecta un error tras tres frames. Para verificar una pérdida física en un equipo de laboratorio dedicado, usar el modo de observación:

```bash
LIOCAST_LOG=warn bash tools/gpu-recovery-evidence.sh observe liucast /dev/dri/renderD128 /dev/dri/renderD129 recovery-evidence
```

Tras el mensaje `ready`, provocar la pérdida del dispositivo primario con el procedimiento aprobado del laboratorio. Solo se aprueba si el encoder devuelve un error real después de `ready`, el segundo encoder emite un IDR compatible y al menos otro frame, y el MKV se valida. Sin fallo, el comando termina con error. El [harness de evidencia](../tools/gpu-recovery-evidence.sh) guarda el log, MKV y PTS en un directorio nuevo, exige decodificación completa y comprueba que los PTS de vídeo sean estrictamente crecientes. También acepta `injected` en lugar de `observe` para probar sin desconectar nada. Para certificar una pérdida física, correlacionar el log con el registro externo del dispositivo. No ejecutar un reset en un host compartido. Un timeout del driver no constituye una recuperación.

El workflow manual `native runtime` ejecuta `runtime-test` en runners x64 y ARM64 de Linux y Windows y conserva el log. Comprueba arquitectura, llamadas Blood reales (incluido el shader) y escritura/lectura de MKV sintético. No cubre VA-API ni ingest en Windows. Requiere que el repositorio tenga acceso a los runners indicados.

El harness GPU resuelve ambos nodos vía sysfs antes de iniciar la sesión y los registra en `devices.tsv`. Rechaza alias o nodos que apunten al mismo dispositivo; ese registro permite identificar el primario en los logs del laboratorio.

La evidencia incluye `video-packets.csv` y `video-time-base.txt`. El harness exige que el timestamp del IDR registrado al cambiar de encoder corresponda a un keyframe del MKV, con vídeo grabado antes y después; los PTS crecientes por sí solos no prueban que se haya grabado el cambio.

Sin publicar el código, copiar `liucast.exe`, `liucast_blood_probe.dll` y [runtime-windows.cmd](../tools/runtime-windows.cmd) al mismo directorio en un equipo Windows ARM64 con el redistribuible de Visual C++ ARM64. Ejecutar `runtime-windows.cmd` desde `cmd.exe` nativo y conservar `runtime.log`. El script exige que la arquitectura de LiuCast coincida con la del intérprete y propaga un error si la prueba falla; en ARM64 el log debe contener `runtime-test: ok windows aarch64`.

### Resultados de la verificación local

| Prueba | Resultado |
|---|---|
| `xtask verify`, `xtask matrix` | Pasaron; la matriz cubrió los cuatro targets con `check` y Clippy. |
| `runtime-test` (histórico, Blood 0.0.23) | Pasó en Linux x64 nativo, Linux ARM64 bajo QEMU y Windows x64 bajo Wine. Windows ARM64 se enlazó con su DLL Blood, pero no se ejecutó. El toolchain vigente es 0.0.30. |
| Simulcast H.264/AAC-LC | Dos receptores RTMPS locales autenticados confirmaron el primer par de paquetes A/V antes de cualquier reconexión. Pasó también con VA-API y AAC por software; se comprobó el aislamiento ante el rechazo de un tercer destino. No se emitió a Twitch ni YouTube. |
| Pérdida de encoder | El fallo inyectado activó el encoder VA-API de reserva. FFmpeg decodificó todo el MKV y `ffprobe` confirmó PTS estrictamente crecientes en sus 53 paquetes de vídeo. Sin fallo físico, el modo de observación llegó a `ready` y terminó con el error esperado, sin falso positivo. |

## Ruta hasta 50 % de Blood

`cargo run --locked -p xtask -- loc` mide líneas léxicas de producción en `crates/` y `blood/`; `loc --require-half` permite exigir el umbral de forma explícita sin romper el gate existente mientras se migra. Blood compila los programas LiuCast y los fragmentos WGSL/GLSL acotados (ABI v5), ejecuta sus operaciones y combina las máscaras alfa. Rust conserva la validación de las respuestas de la ABI, el muestreo en coordenadas del canvas y la posesión de buffers. Si falla la máscara, la capa se oculta. No se cuenta código duplicado, compilado o generado.

Presupuesto orientativo a tamaño total constante; cada hito debe **reemplazar** producción Rust medida, no añadir una segunda implementación activa:

| Orden | Portar a Blood | Objetivo acumulado de sustitución |
|---|---|---:|
| 1 | Validación del DAG, estado de widgets y políticas de resync y replay | 5.000 |
| 2 | Serialización, parsers de contenedores y paquetes, códecs y DSP portables | 15.000 |
| 3 | Composición de escenas, píxeles, audio, render de editor e interacción pura | 28.000 |
| 4 | Control de grabación, preflight y lógica portable restante de aplicación y UI | 38.000 |

Por hito: fijar vectores dorados y comparar las salidas de Rust y Blood, migrar a ABI versionada con límites validados, verificar en los cuatro runtimes, retirar la ruta Rust reemplazada y volver a medir. El ABI v6 calcula el porcentaje de metas y el desvanecimiento de alertas en un lote de hasta 16 widgets, fuera del hilo de vídeo. Mantener FFI de OS/GPU, propiedad de buffers y el transporte TLS revisado en Rust; no cambiar TLS ni la política de salida RAW para alcanzar el porcentaje. Recalcular el presupuesto si varía el denominador. La migración completa no forma parte del parche inicial.

### Orden de aplicación

1. Motor y ABI: [dag.blood](../blood/engine/dag.blood), [probe.blood](../blood/probe/probe.blood), [probe Windows](../blood/probe-win/probe.blood), [engine.rs](../crates/blood/src/engine.rs), [exportaciones Rust](../crates/blood/src/lib.rs).
2. Tipos, puertos y paleta: [grafo](../crates/graph/src/lib.rs), [UI nativa](../crates/ui/src/native/mod.rs), [prueba de paleta](../crates/ui-core/src/lib.rs).
3. Evaluación y grabación: [widget_shader.rs](../crates/app/src/widget_shader.rs), [widget_runtime.rs](../crates/app/src/widget_runtime.rs), [preflight.rs](../crates/app/src/preflight.rs), [record_live.rs](../crates/app/src/record_live.rs), [CLI](../crates/app/src/main.rs). Las pruebas de composición y de fallo inyectado están en los módulos respectivos.
4. Medición y ejecución: [loc.rs](../crates/xtask/src/loc.rs), [xtask](../crates/xtask/src/main.rs), [workflow runtime](../.github/workflows/runtime.yml).

El exportador de [replay](../crates/replay/src/lib.rs) usa el ABI v7: Blood elige el índice de inicio por ventana y keyframe; Rust conserva los paquetes y escribe el contenedor. La llamada ocurre al exportar, no al insertar paquetes en el buffer.

El [worker de widgets](../crates/app/src/widget_runtime.rs) usa el ABI v8 para reducir lotes de hasta 256 eventos. Blood descarta eventos ya vistos, conserva los cuatro chats más recientes y selecciona la última alerta y la última actualización de cada meta o label vinculado. Rust conserva las cadenas y el reloj. Un error rechaza el lote completo sin avanzar el cursor ni alterar el estado anterior; la captura y la transmisión no esperan a esta llamada.

El [plan del DAG](../crates/graph/src/realtime.rs) usa el ABI v9: Blood asigna los slots de ejecución por puerto tras validar tipos, conexiones y ciclos. Rust verifica que los slots correspondan a los cables originales y conserva los identificadores de escena. La compilación ocurre en el hilo de control, sin llamadas ABI nuevas por frame.

La [validación del proyecto](../crates/graph/src/lib.rs) usa el ABI v10 para determinar en la misma pasada topológica qué nodos son alcanzables desde las fuentes por conexiones directas, sin contar realimentación. Los builds sin Blood conservan el fallback de edición offline.

El ABI v11 rasteriza el fondo, la barra de progreso y los glifos del panel de widgets en Blood. Rust conserva el texto, la tabla de glifos compartida con el editor y la propiedad de los buffers. Si falla el raster, solo se oculta la capa afectada.

El ABI v12 valida y decodifica juntos los tres colores del tema. Si un color no es `#RRGGBB`, se identifica el campo y se conserva el perfil anterior durante la recarga.

El ABI v13 selecciona las dependencias de widgets de cada salida en orden topológico. Blood valida que todo cable apunte a un slot anterior y marca únicamente los nodos que alimentan la raíz, incluidos los de máscara. Rust conserva los identificadores y los tipos, y aplica el límite de 32 nodos seleccionados por salida. Si falla esta selección, `preflight` informa el error y la grabación continúa sin overlays; no se invoca desde el hilo de vídeo.

El ABI v14 inicia la migración de contenedores: [ebml.blood](../blood/engine/ebml.blood) descodifica IDs, tamaños y números de pista VINT del [lector MKV](../crates/mkv/src/lib.rs). Cruzan como máximo 12 bytes de entrada por llamada; Rust conserva los buffers y la escritura en vivo no cambia. Si una cabecera está incompleta, el lector conserva los bloques previos; un fallo del runtime Blood se propaga como error, no como fin de archivo.

El ABI v15 descodifica todo el prefijo de `SimpleBlock` en una sola llamada de hasta 11 bytes: pista, desplazamiento del payload, timestamp relativo con saturación e indicador de keyframe. Rust conserva la propiedad del payload. Se omiten los prefijos incompletos sin perder los bloques completos.

El ABI v16 genera el prefijo del clúster MKV, incluido su `SimpleBlock`, sin copiar el payload a través de la ABI. El muxer adjunta el payload en Rust y escribe el clúster como antes; elimina dos buffers intermedios. Una prueba compara bytes exactos al cruzar límites VINT de pista y tamaño, y comprueba que un tamaño no representable deja intacto el búfer de salida.

El ABI v17 sustituye el codificador Rust de ID y tamaño EBML para los elementos de inicialización del muxer. Comparte el codificador VINT con el clúster y conserva el prefijo exacto del segmento de longitud desconocida. No se añaden llamadas al camino por frame.

El ABI v18 genera en una llamada la cabecera EBML fija y el prefijo del segmento de longitud desconocida. La prueba del muxer compara el resultado byte a byte, incluido el inicio de `Info`. Las pistas, el payload y la escritura siguen bajo control de Rust.

El ABI v19 genera los elementos `Video` y `Audio` de cada pista al abrir el muxer. Se comparan vectores de bytes para vídeo comprimido, RGBA, audio comprimido y PCM S16LE. Rust conserva las pistas, los datos privados del códec y el payload. No se añaden llamadas por frame ni se modifica el bloqueo de RAW externo.

El ABI v20 añade `Info` a la cabecera de streaming generada por Blood: escala
de 1 ms, aplicaciones de mux/escritura y duración omitida. Sustituye el armado
en Rust y reduce las llamadas ABI al abrir el muxer. La regresión compara los
bytes exactos hasta `Tracks`; no cambia el camino por frame.

El ABI v21 genera las cabeceras `TrackEntry`, `Name`, `CodecID` y
`CodecPrivate`, junto con los campos fijos de pista. Solo recibe longitudes,
tipo e identificador; Rust intercala los bytes originales sin copiarlos a
Blood y sin un búfer temporal por pista. Una prueba compara bytes exactos
con un nombre UTF-8 y tamaños de uno y dos bytes VINT.

El ABI v22 clasifica cada elemento EBML como completo o limitado por los
bytes restantes. Solo cruza la cabecera (hasta 12 bytes) y la longitud del
contenedor. Rust conserva los payloads y solo rescata bloques completos de
segmentos o clústeres truncados; no interpreta una caída de la ABI como EOF.

El ABI v23 valida hasta 16 bindings de widgets y devuelve sus índices
originales ordenados por ID. Cada registro lleva ID de 53 bits, tipo,
presencia de campos, objetivo y TTL. Blood rechaza IDs duplicados,
campos que no pertenecen al tipo y valores de binding fuera de rango.
Rust conserva el JSON y los textos; un perfil inválido no se publica.
La prueba de recarga comprueba que un binding inválido marca el estado
degradado y conserva los píxeles de la última superposición válida.

Con el ABI v23, el contador registra 1.526 líneas Blood y 71.288 Rust
de producción (2,095751 % Blood). `loc --require-half` sigue fallando;
a tamaño total constante faltaría sustituir 34.881 líneas no Blood.

El ABI v24 decodifica enteros EBML big-endian de hasta ocho bytes y
valida los tipos de pista de vídeo y audio. Se aplica a `TrackNumber`,
`TrackType`, `TimestampScale` y al timestamp de clúster. Los timestamps
opcionales de más de ocho bytes conservan el valor previo; un fallo del
runtime Blood se propaga. Los paquetes multimedia no cruzan esta ABI.
