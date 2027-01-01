# Frontera Blood–Rust de LiuCast

## Objetivo

Mantener una interfaz pequeña y sustituible entre el núcleo de dominio y el
sistema anfitrión. Linux usa una **ABI C mediante staticlib** y Windows una
**DLL cargada dinámicamente**. Los mensajes de negocio se versionarán por
encima de esos transportes. Un cambio de transporte a un proceso auxiliar no
debe obligar a reescribir el dominio.

## Reglas

1. Ningún tipo de Rust o Blood atraviesa la frontera directamente.
2. Las slices se representan como `(puntero, longitud)` y tienen un propietario
   explícito. Los punteros nulos solo son válidos con longitud cero.
3. Los parámetros mutables son exclusivos durante toda la llamada. Los
   inmutables no pueden modificarse mediante callbacks, globales ni otros hilos.
4. Cada llamada comprueba el registro de trap del hilo antes de aceptar un
   resultado.
5. Los hilos que llamen a Blood se registran con `blood_thread_enter` y se dan de
   baja con `blood_thread_leave`.
6. No se envían secretos ni tokens a Blood. Las ABI de UI y planificación
   tampoco reciben frames de vídeo ni buffers de audio. Los kernels de
   widgets son una excepción explícita: procesan regiones RGBA y máscaras
   acotadas, con buffers propiedad de Rust.
7. Los comandos y eventos de negocio llevarán versión de ABI y de esquema.
8. Las llamadas al motor se documentan por ruta: por ejemplo, el worker de
   vídeo usa Blood para pacing y composición de widgets. Rust conserva la
   captura, la codificación, los sockets y el transporte TLS.

## Paquetes Blood

- `blood/probe`: transporte/FFI, callbacks, hilos, traps y exportación de
  geometría del estudio; se enlaza con Rust en Linux.
- `blood/probe-win`: variante Windows sin callbacks importados (solo
  `liucast_blood_probe_pure`), usada para la DLL `cdylib`.
- `blood/core`: reglas puras de layout y presentación con pruebas y lint;
  ambas sondas comparten su geometría mediante una dependencia interna.
- `blood/engine`: DAG, pacing, políticas de replay y widgets, y tratamiento
  de cabeceras EBML e ISO BMFF. Véanse el [DAG](phase1-dag-obs.md) y los
  [widgets nativos](phase3-native-widgets.md).
- `blood/workspace.blood`: raíz común y versión de toolchain 0.0.30.

### Geometría del estudio, ABI v1

`liucast_blood_studio_layout_v1` recibe slices de `u32`: entrada
`[1, ancho, alto, izquierda, derecha, monitores]`, salida
`[1, izquierda, derecha, monitores, inicio_contenido]`. Devuelve 0 al completar,
1 para tamaños incorrectos y 2 para versión o dimensiones inválidas; valida
antes de escribir. Los buffers pertenecen a Rust y sólo duran la llamada.
`studio_geometry` registra el hilo, comprueba traps y valida la respuesta.
Este mensaje mantiene compatibilidad de ABI; no alimenta Studio Lite.

### Studio Lite: mensaje v5 sobre la misma exportación

Entrada `[5, ancho_físico, alto_físico, escala_pct, izquierda, derecha, monitores]`.
Respuesta `[5, ancho_físico, alto_físico, escala_efectiva_pct, ancho_lógico,
alto_lógico, izquierda, derecha, monitores, ancho_grafo, alto_grafo]`, todo
en `u32`. Blood limita dimensiones y paneles y presenta siempre a escala 100
con tamaño lógico igual al físico. La escala pedida 125/150 se acepta y se
descarta para que el anfitrión no reescale el framebuffer. Rust valida la
respuesta antes de rasterizar. No hay fallback de geometría: se requiere una
biblioteca Blood que admita v5. No cruzan píxeles ni audio.

Ambas interfaces headless, incluido el fallback al no poder abrir una ventana,
usan un controlador offline: no sondean dispositivos de captura ni codificación.
La captura sintética sigue disponible como capacidad; las fuentes físicas se
marcan como contrato sin detectar. Las capacidades declaradas de transporte
no representan sesiones abiertas.

Studio Lite v6 recibe `[6, luminancia...]` (de 1 a 256 muestras de 8 bits)
y devuelve `[6, frecuencia[16]]`. Rust toma las muestras del snapshot de
PROGRAM y valida que las frecuencias sumen el número de muestras. No cruza
el frame ni se añade trabajo a los hilos de captura o transmisión.

Studio Lite v7 recibe `[7, ancho_panel, alto_panel, ancho_fuente, alto_fuente]`
y devuelve `[7, x, y, ancho, alto, acción_dx, acción_dy, título_dx, título_dy]`.
Blood centra la imagen con aritmética entera, conserva al menos un píxel por
eje y calcula los márgenes del 5 % y 10 %. Rust valida y dibuja; solo cruzan
dimensiones y coordenadas.

Studio Lite v8 recibe `[8, zoom, pasos, cursor_x, cursor_y, pan_x, pan_y]`
y devuelve `[8, zoom, pan_x, pan_y]`. Los pasos y coordenadas son enteros
con signo codificados como palabras de 32 bits; el cursor es relativo al
panel. Blood limita el zoom a 25–200 % y ajusta el paneo con redondeo al
entero más próximo (empates alejándose de cero). Rust agrupa los eventos
y conserva el estado anterior si falla el cálculo.

Studio Lite v9 recibe `[9, modo, zoom, x, y, origen_x, origen_y, pan_x, pan_y]`
y devuelve `[9, x, y]`. Los modos 0, 1 y 2 calculan respectivamente el
punto de selección, el desplazamiento de arrastre y el paneo resultante.
Comparte el redondeo de v8 y satura las coordenadas a `i32`. Rust conserva
el estado del gesto y no publica el evento si falla Blood.

Studio Lite v10 recibe `[10, divisor, extensión, cursor]` en coordenadas
lógicas y devuelve `[10, tamaño]`. Blood aplica los límites de la bandeja
izquierda, el inspector derecho o los monitores. Rust solo reemplaza el
tamaño del divisor activo. Ya no se calculan límites para la UI retirada.

Studio Lite v11 recibe `[11, valor, máximo, snap]` y devuelve `[11, coordenada]`.
Blood recorta al máximo y, si snap es 1, redondea a la rejilla de 24 px.
`UiCore` usa esa coordenada al mover o añadir nodos.

Studio Lite v12 recibe `[12, categoría]` (0 entrada, 1 filtro, 2 widget,
3 salida) y devuelve `[12, cuenta, índices...]`. Blood posee el catálogo
tipado de la paleta; Rust solo traduce cada índice a `NodeKind`.

Diagnóstico v13 recibe 24 palabras enteras: ciclo, mock, huella previa y
estado de portal, PipeWire, DRM, ALSA, GPU, VA-API, DXGI, WGC y WASAPI.
Devuelve `[13, overall, changed, fingerprint, retry_ms, portal, drm, alsa,
vaapi, pipewire, mock, cycle]`. Blood clasifica, aplica los mocks
deterministas y decide el intervalo. Rust solo recoge enteros del SO.
No cruzan frames, tokens ni claves.

Catálogo v14 recibe `[14]` y devuelve `[14, 3, 0, 1, 2]`. Blood posee los
índices de los presets de grafo; Rust traduce cada índice a `PRESETS`.

Módulos v15 recibe `[15, estado]` (0 no disponible, 1 contrato, 2 live) y
devuelve `[15, puede_activar]`. Solo el estado live puede activarse.
`[EMITIR]` sigue bloqueado hasta el puente audiovisual.

Plataforma v16 recibe `[16, so]` (1 Linux, 2 Windows, 3 macOS, 4 otro) y
devuelve `[16, estado]` (0 no soportado, 1 pendiente, 2 anfitrión). macOS
queda pendiente hasta tener backend real.

El motor v25 inspecciona hasta 16 bytes de cabecera fMP4 y recibe el
tamaño restante del contenedor. Blood valida el alcance de cada caja;
Rust conserva sus datos. Se mantienen las cajas externas de longitud
extendida o hasta EOF, la recuperación de fragmentos previos ante una
cola truncada y el rechazo estricto de cajas internas inválidas.

El motor v26 interpreta los prefijos `mfhd`, `tfhd`, `tfdt` y `trun`
(hasta 32 bytes por caja). Blood valida la cuenta de muestras antes de
recorrerlas; Rust comprueba los límites de la respuesta y conserva las
tablas de muestras y los datos multimedia.

El motor v27 descodifica las filas de `trun` en lotes de hasta 64 muestras.
Blood aplica valores por defecto y banderas de primera muestra, conserva
el desplazamiento de composición con signo y arrastra el tiempo de
decodificación saturado al siguiente lote. Solo cruzan filas de metadatos;
los datos de `mdat` quedan en Rust.

El motor v28 genera las cajas fijas `ftyp`, `mvhd`, `tkhd`, `mdhd` y
`trex` al abrir el muxer fMP4. Rust serializa las palabras en big-endian
y conserva los nombres, la configuración privada de códecs y la escritura.
El motor v29 también calcula los tamaños de las cajas anidadas de cada pista a
partir de las longitudes del nombre y de la entrada de muestra. Rust
inserta ambos datos en los puntos de unión, sin pasarlos a Blood.

El motor v30 genera el prefijo ISO BMFF de la entrada de muestra de audio
o vídeo y valida su tamaño de 32 bits. Solo recibe tipo, dimensiones o
frecuencia y canales, y longitud de la caja hija; Rust conserva sus bytes
y la política de rechazo de vídeo RAW.
No se añade ninguna llamada Blood al camino de escritura por frame.

### Maqueta funcional independiente: mensajes v2/v3/v4 sobre la misma exportación

La maqueta `--blood-design` usa `blood/core/design.blood`, sin reutilizar el
layout legado. No representa el rediseño visual definitivo.
Se mantiene la exportación `liucast_blood_studio_layout_v1` para no cambiar
los símbolos de la DLL. La versión del **mensaje** identifica cada ruta:

- v2: 16 palabras, `[2, ancho, alto, acción, estado_local[8], x, y, 0, 0]`.
  Permite pruebas de maqueta y transiciones locales sin motor.
- v3: mismo prefijo de 16 palabras con versión 3, nueve palabras de capacidades
  y estado del motor, doce palabras de tipos de puertos (entrada/salida por
  seis nodos), diez etiquetas ASCII prefijadas por longitud y una lista de
  conexiones. Cada conexión son cinco palabras: índices de nodo origen/destino,
  puertos y tipo. Las etiquetas tienen hasta 512 caracteres; se valida tamaño,
  selección, número de conexiones y límites antes de escribir la respuesta.
- v4: conserva el prefijo y los puertos de v3; incluye trece etiquetas en vez
  de diez. Las tres nuevas son la ruta editable (cola visible), el error/estado
  de validación y los parámetros LUT reales. Los bits 11/12 de capacidades
  indican selección LUT/validación en curso. La lista de conexiones sigue a
  las trece etiquetas. Blood dibuja el modal y bloquea los clics de fondo;
  durante validación solo permite cancelar. Los mensajes truncados se rechazan
  sin escribir la respuesta. La ruta no contiene credenciales.
  El modal OAuth (estado 7) reutiliza estas tres posiciones para Client ID
  publico Twitch, Client ID publico Google y ayuda de teclado; no agrega otra
  version del ABI. Es mutuamente exclusivo con el editor LUT.

La respuesta conserva `[2, longitud_total, estado_local[8], comandos...]`.
Cada comando tiene ocho palabras: tipo, x, y, ancho, alto, color, acción/bus y
longitud de texto; después aparecen las palabras de texto ASCII. Tipos:
rectángulo (1), texto (2), panel recortado (3), barrera modal de entrada (4) y
monitor del motor (5, bus 0 PREVIEW/1 PROGRAM). Rust valida los comandos y
rasteriza; el tipo 5 usa los buffers `Arc<Vec<u32>>` del snapshot **después**
de volver de Blood. No cruzan la frontera píxeles, audio, claves ni tokens.

`crates/app/src/blood_studio.rs` adapta acciones a eventos existentes del motor:
selección, agregado/enlace de nodos, CUT, historial/bypass, mixer y grabación
local. Los eventos de emisión están bloqueados en este adaptador. El bucle
nativo reutiliza los workers existentes; headless renderiza el snapshot sin
arrancar captura ni salidas. El fallo de Blood en la UI nueva es explícito,
no una sustitución silenciosa por el diseño viejo.

`crates/app/src/lut_editor.rs` mantiene el borrador fuera del grafo y valida
archivos `.cube` con el parser de vídeo existente en un worker acotado a un
trabajo y 16 MiB de entrada. Cancelar descarta el resultado, no interrumpe una
lectura del sistema operativo. Solo un resultado vigente puede publicar la
ruta mediante `UiCore::set_lut_file`; el archivo se vuelve a leer al construir
el pipeline. Intensidad/tetraedral/orden/espacios reutilizan los eventos del
inspector y cambian PREVIEW inmediatamente. Comparación A/B no genera acción.

`crates/app/src/oauth_session.rs` mantiene el intento nativo fuera de la UI.
Tres booleanos de `OAuthView` cruzan como bits 13/14/15 en las capacidades
v3/v4: Client ID Twitch configurado, YouTube configurado e intento pendiente.
El bit 16 indica foco en el campo Google. Solo durante el formulario cruzan
las colas visibles de los **IDs publicos** en etiquetas v4 10/11; la 12 es
ayuda. El borrador queda fuera del motor y no se persiste. State, verifier,
codigo y tokens no cruzan esa frontera. La URI fija de retorno Twitch se
muestra como instruccion estatica, no como un valor privado del intento.
Los bits 17/18 son frescura de la validacion privada Twitch/YouTube. Blood
muestra VALIDADA solo con esos bits y nunca los convierte en EN VIVO.
Blood habilita acciones 60/61 solo si el proveedor esta configurado y no hay
worker pendiente; 62 abre configuracion sin worker, 206/207 seleccionan campo,
208 valida/publica ambos IDs, 209 vacia y 210 alterna el foco. 24 cancela el
borrador y regresa a LOGIN, o cierra/cancela el intento fuera del formulario.
Tab/Enter/Backspace se capturan en el modal y no ejecutan atajos del motor;
otro modal se rechaza hasta aplicar/cancelar. La etiqueta de estado es texto publico
sanitizado, no una respuesta de proveedor ni el cuerpo de un error.
El bit 19 solo selecciona YouTube en la confirmacion de borrado (estado 8);
no indica presencia de una credencial ni contiene identidad/token. Las
acciones 221/222 abren confirmacion local Twitch/YouTube sin leer el almacen;
223 solo inicia eliminacion tras confirmar con clic, 24 cancela antes.
Enter no confirma y otros controles quedan bloqueados por el controlador
nativo mientras el modal este abierto, incluidos eventos residuales de texto
del inspector; cerrar la ventana sigue permitido. El formulario publico
conserva sus eventos de texto. Login, revision y borrado comparten
el limite de una tarea pendiente. El borrado confirmado no es cancelable:
quita la sesion privada y publica exito o fallo parcial sanitizado sin tocar
PROGRAM, stream keys ni otra cuenta. No equivale a revocacion remota.
Validacion de identidad reutiliza `liucast-auth`; la publicacion guarda una
unica credencial de sistema solo si el resultado no fue cancelado. Headless
no inicia el intento aunque se proporcionen IDs en la CLI.

`crates/app/src/oauth_vigilance.rs` conserva tokens y plazos monotonicos fuera
del snapshot. Un resultado de login lleva hora de finalizacion del worker;
publicarlo tarde no extiende su vigencia. El mismo worker revalida cada
50 minutos, sin guardar ni eliminar credenciales. La vigencia recibida solo
acorta la conocida. Caducidad, error o cancelacion retiran el estado verificado
y exigen reautorizar; cambiar un Client ID invalida solo su sesion privada.
El formulario puede seguir editandose durante una revision, pero aplicar se
bloquea. No hay restauracion/renovacion automatica ni revocacion remota.

Acciones 230/231 de LOGIN restauran explicitamente Twitch/YouTube, solo con
Client ID y sin modal/trabajo pendiente. No agregan etiquetas ni bits al ABI:
se reutilizan configuracion, busy y frescura existentes. El worker lee tokens
fuera del hilo UI y valida antes de instalar una sesion; no abre navegador ni
guarda, elimina o renueva credenciales. Cancelacion/error/resultado tardio no
publican VALIDADA. La duracion relativa cargada se descarta: solo el TTL actual
de Twitch puede acotar la nueva sesion; YouTube conserva vigencia desconocida
y plazo de comprobacion de 50 minutos, no prueba origen del Client ID.
No hay lectura al arrancar y PREVIEW/PROGRAM permanecen fuera del flujo OAuth.

Acciones 240/241 renuevan explicitamente con las mismas guardas, flags y
tarea unica que 230/231. `oauth_renewal.rs` separa grant/rotacion y limites de
vigencia de la UI: usa el motor HTTP existente, conserva el refresh solo si
la respuesta lo omite y valida identidad antes de guardar/publicar. Google
nativo solicita offline sin ampliar scopes. El guardado conjunto se hace
al publicar en el hilo UI, como login, con latencia OS no medida. Error,
cancelacion o entrega tardia no publican VALIDADA; descartar localmente no
deshace una rotacion remota. Sin refresco pide OAUTH, sin retry/browser fallback.
LOGIN mide 460x308 y queda debajo de los monitores, sin efectos sobre el video.

`stream_keys.rs` posee el buffer privado y el worker de escritura. La accion
21 abre estado modal 9; 260 guarda, 261/262/263 seleccionan Twitch/YouTube/RTMP,
264 vacia, 265 cicla destino con borrado y 266 enfoca. `StreamKeyView` contiene
solo destino, longitud y busy: etiquetas 10/11/12 reutilizadas con destino,
mascara y longitud; bits 20/21 indican busy/buffer no vacio. Sin ampliar ABI v4.
La UI Blood 560x308 queda debajo del video; no recibe valores ni los guarda.

Un solo worker escribe en el servicio de preflight; no se leen claves ni hay
red, emision o cancelacion despues de confirmar. Las fallas son sanitizadas.
El main captura texto residual hasta terminar el lote; pausa OAuth mientras
el modal esta abierto, sin extender deadlines. X11/Win32 no registran raw
teclas/caracteres ni eventos de texto. Win32 evita duplicar WM_CHAR/KeyDown;
X11 resuelve Shift/Lock con XLookupString, usando la misma biblioteca Xlib.
Captura inmediata de teclado al abrir; Ctrl+S no persiste el valor. PEGAR y
OBTENER OAUTH siguen deshabilitados, sin success-shaped fallbacks.

## Sonda actual

La sonda de Fase 0 ejercita las dos direcciones de llamada:

- Rust → Blood: `liucast_blood_probe` recibe un payload y un búfer de salida.
- Blood → Rust: `Host.emit` invoca `liucast_host_emit` con el payload original.
- Blood devuelve el payload invertido para demostrar que no es una simple
  llamada local dentro de Rust.

El paquete de la sonda se compila con `toolchain: "0.0.30"`. Linux usa un
`staticlib` para los objetivos nativo y ARM64 (gnu o musl). Windows usa un
`cdylib` cargado mediante `LoadLibraryW` y `GetProcAddress`, porque el backend
actual de Blood no emite `staticlib` para Windows. En Windows se usa el paquete
`blood/probe-win` (solo `liucast_blood_probe_pure`, sin importar
`liucast_host_emit`); `crates/blood/build.rs` resuelve las librerías de
importación MSVC desde `LIB` o desde el caché de cargo-xwin
(`~/.cache/cargo-xwin/xwin/{crt/lib,sdk/lib/um,sdk/lib/ucrt}/<arch>`) y copia
`liucast_blood_probe.dll` a `target/<triple>/<profile>/` junto al `.exe`.
Al ejecutarse, `BloodRuntime::load_default` busca en este orden:
`LIOCAST_BLOOD_LIBRARY` (variable de entorno), la DLL junto al `.exe`, y la ruta
grabada en tiempo de compilación.

`LIOCAST_BLOOD_SKIP_BUILD=1` es el único flag de omisión del build de Blood.
Acepta `1`/`true`/`yes`/`on` (y `0`/`false`/`no`/`off` o ausencia para compilar
normalmente); cualquier otro valor falla el build script en lugar de omitirse
por accidente. `xtask matrix` lo activa automáticamente solo cuando el objetivo
no coincide con el host, y `xtask package` lo usa explícitamente para los dos
ejecutables Windows. En Linux el flag compila el stub Rust explícito y el
runtime informa `Blood unavailable`; nunca se presenta el stub como runtime
real. `xtask windows-dll` fuerza `LIOCAST_BLOOD_SKIP_BUILD=0` y valida la DLL
resultante.

### Paso de enlace en host Windows nativo

`cargo run -p xtask -- windows-dll` (sin `--target` usa el triple del host) es
el paso reproducible: ejecútalo desde *Developer Command Prompt for VS* o con
`LIB` apuntando a las librerías de importación MSVC
(`<VS>/VC/Tools/MSVC/<ver>/lib/<arch>`, `<Windows Kits>/10/Lib/<ver>/um/<arch>`
y `.../ucrt/<arch>`) para que `blood build --target windows-*` resuelva
`kernel32.lib` con `lld-link`. En Linux cruzado se prefiere el caché de
`cargo-xwin` (`XWIN_CACHE_DIR`, `XDG_CACHE_HOME`, `~/.cache/cargo-xwin` o
`LOCALAPPDATA`). El comando compila la DLL, la localiza en
`target/<triple>/<profile>/liucast_blood_probe.dll` (el `build.rs` la copia junto
al `.exe`) y verifica con un parser PE interno que la máquina y las siete
exportaciones requeridas estén presentes; si no hay librerías MSVC, falla con
un mensaje explícito en lugar de simular la DLL.

**Limitación de Windows:** sin `LIOCAST_BLOOD_SKIP_BUILD=1` el build de Windows
sí genera la DLL real (`liucast_blood_probe_pure`, sin callbacks importados) en
los hosts que disponen de librerías MSVC (`LIB` o caché de cargo-xwin); si esas
librerías faltan, el build script emite un warning, activa `blood_skip_build` y
el ejecutable informa Blood no disponible en runtime. No se simula la DLL ni se
afirma ejecución nativa Windows si solo se ejecutó `cargo check`. Los paquetes
Linux sí enlazan la staticlib real de Blood.

El compilador instalado corresponde a Blood 0.0.30 `compiler #b47e811c`
(store vintage `#0a10e4f8`). El binario del toolchain tiene SHA-256
`40aa10632fa7fbcbbbd40fef9c830db6f9e4e7b67546ec5d76a7f82db5a077d4`.
El archivo de release `blood-0.0.30-linux-x86_64.tar.gz` tiene SHA-256
`634709a5df3dcea0b6922ad6d48c426cfe92987f1457c4a13e678ab4915cf1ab`.

No debe afirmarse que la DLL de Windows o la biblioteca de Linux/ARM64 se han
validado en ejecución si solo se ejecutó `cargo check`. La entrada `probe` es la
entrada de transporte Linux; la geometría compartida de `blood/core` ya forma
parte de la ABI de negocio v1 en Linux y Windows.

## Evolución prevista

El [núcleo DAG de Fase 1](phase1-dag-obs.md#núcleo-y-contrato) usa una
exportación independiente: `liucast_blood_dag_order_v1`. Solo transporta
topología y clases de puerto; el mensaje v31 entrega también el puerto seco
autorizado por paso. La compilación no se llama desde los hilos de medios.

La ABI de negocio tendrá operaciones equivalentes a:

- `abi_version`
- `create` / `destroy`
- `dispatch(command)`
- `poll_events()`
- `snapshot()`

Los mensajes de negocio se probarán con casos dorados comunes para Blood y
Rust. Ambas implementaciones deberán producir las mismas salidas antes de
sustituir una por otra.