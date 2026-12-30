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
6. No se envían secretos, tokens, frames de vídeo ni buffers de audio.
7. Los comandos y eventos de negocio llevarán versión de ABI y de esquema.
8. Blood no se ejecuta en los hilos de captura, codificación, audio ni red.

## Paquetes Blood

- `blood/probe`: transporte/FFI, callbacks, hilos, traps y exportación de
  geometría del estudio; se enlaza con Rust en Linux.
- `blood/probe-win`: variante Windows sin callbacks importados (solo
  `liucast_blood_probe_pure`), usada para la DLL `cdylib`.
- `blood/core`: reglas puras de layout y presentación con pruebas y lint;
  ambas sondas comparten su geometría mediante una dependencia interna.
- `blood/workspace.blood`: raíz común y versión de toolchain 0.0.23.

### Geometría del estudio, ABI v1

`liucast_blood_studio_layout_v1` recibe slices de `u32`: entrada
`[1, ancho, alto, izquierda, derecha, monitores]`, salida
`[1, izquierda, derecha, monitores, inicio_contenido]`. Devuelve 0 al completar,
1 para tamaños incorrectos y 2 para versión o dimensiones inválidas; valida
antes de escribir. Los buffers pertenecen a Rust y sólo duran la llamada.
`studio_geometry` registra el hilo, comprueba traps y valida la respuesta.
El renderer usa estas reglas reales; si Blood no está disponible, muestra y
registra explícitamente el fallback Rust. No se trasladan frames ni audio.

### Diseño independiente: mensajes v2/v3/v4 sobre la misma exportación

La UI nueva usa `blood/core/design.blood`, sin reutilizar el layout legacy.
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

El paquete de la sonda se compila con `toolchain: "0.0.23"`. Linux usa un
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

El compilador instalado corresponde a `compiler #304e45c1` y el archivo de
toolchain tiene SHA-256
`22bc7b4896607dfc0d69dab91db54416b94367b81646e77d12054f682866ec9a`.

No debe afirmarse que la DLL de Windows o la biblioteca de Linux/ARM64 se han
validado en ejecución si solo se ejecutó `cargo check`. La entrada `probe` es la
entrada de transporte Linux; la geometría compartida de `blood/core` ya forma
parte de la ABI de negocio v1 en Linux y Windows.

## Evolución prevista

La ABI de negocio tendrá operaciones equivalentes a:

- `abi_version`
- `create` / `destroy`
- `dispatch(command)`
- `poll_events()`
- `snapshot()`

Los mensajes de negocio se probarán con casos dorados comunes para Blood y
Rust. Ambas implementaciones deberán producir las mismas salidas antes de
sustituir una por otra.