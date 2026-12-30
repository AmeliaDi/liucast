# OAuth de escritorio: registros y estado real

Fuentes oficiales consultadas el 30-12-2026. Esta guia describe los registros
necesarios. **El intento nativo esta conectado y probado con contratos locales,
no con cuentas reales de proveedores**. Los botones Twitch/YouTube de la UI
Blood se habilitan solo al configurar su Client ID publico y si no hay otro
intento pendiente. Sin registro siguen deshabilitados. No hay cuentas, tokens ni claves
de ejemplo utilizables, ni login simulado.

## Twitch

1. Registrar una aplicacion propia en la [consola de Twitch](https://dev.twitch.tv/console),
   con cuenta verificada y 2FA. No reutilizar el Client ID de otro programa.
2. Para una aplicacion distribuida de escritorio, usar **Client Type Public**
   y el flujo **Authorization Code con PKCE S256**. Twitch lo documenta para
   clientes publicos; en ese flujo no se incluye `client_secret`. No distribuir
   un secreto de cliente confidencial dentro del ejecutable.
3. Registrar exactamente `http://127.0.0.1:53682/callback`, coherente con
   el valor por defecto de la CLI existente. `LoopbackReceiver::bind_port`
   permite reservar ese puerto y falla explicitamente si ya esta ocupado;
   el intento nativo usa ese puerto.
4. El login actual comprueba identidad con `/validate`, sin permisos de correo,
   chat o emision; envia `scope=` vacio. Para recuperar la clave de emision mediante
   Get Stream Key: `channel:read:stream_key`. Para chat, un incremento distinto
   debera elegir los permisos de sus endpoints concretos; no pedir correo,
   moderacion ni edicion del canal por defecto.
5. El intento comprueba `/validate` antes de guardar: Client ID igual al
   configurado, user_id presente y expires_in entero positivo representable.
   Las sesiones nuevas se revalidan a los 50 minutos; renovacion automatica,
   revocacion remota y validar el mantenimiento con cuentas reales siguen
   pendientes. No se afirma cumplimiento operativo de Twitch solo por
   tener pruebas locales del planificador.
   Obtener una clave no autoriza a iniciar una emision.

Referencias: [registro](https://dev.twitch.tv/docs/authentication/register-app/),
[PKCE publico](https://dev.twitch.tv/docs/authentication/getting-tokens-oauth/#pkce-enhanced-authorization-code-grant-flow),
[scopes](https://dev.twitch.tv/docs/authentication/scopes/),
[validacion](https://dev.twitch.tv/docs/authentication/validate-tokens/).

## YouTube / Google

1. Crear un proyecto propio en Google Cloud, habilitar **YouTube Data API v3**
   y configurar marca, audiencia, contactos y usuarios de prueba en Google Auth
   Platform. La distribucion publica con scopes sensibles puede requerir
   verificacion; no presentar una aplicacion en modo testing como aprobada.
2. Crear un cliente OAuth de tipo **Desktop app**, no Web application. Abrir
   el navegador del sistema, usar PKCE S256 y retorno loopback con un puerto
   libre. `LoopbackReceiver::bind` ofrece esa URI; no usar OOB ni webview embebida.
   La documentacion actual marca `client_secret` como opcional en el intercambio
   desktop: no se solicitara ni incrustara un secreto confidencial en la UI.
3. Separar lectura de administracion. Para consulta de datos, evaluar
   `https://www.googleapis.com/auth/youtube.readonly` segun el endpoint.
   `liveStreams.insert` requiere `youtube` o `youtube.force-ssl`; usar
   `https://www.googleapis.com/auth/youtube.force-ssl` solo cuando se implemente
   ese flujo con consentimiento explicito. Un scope de lectura no habilita crear
   emisiones. El canal tambien debe tener acceso a funciones de directo.
4. El login nativo solicita `access_type=offline` para RENOVAR explicito,
   sin ampliar scopes ni imponer `prompt=consent`.
   El proveedor puede no devolver un refresh token en cada autorizacion.
   OAuth no inicia ni publica un directo por si solo.

Referencias: [OAuth desktop/PKCE](https://developers.google.com/identity/protocols/oauth2/native-app),
[liveStreams.insert y permisos](https://developers.google.com/youtube/v3/live/docs/liveStreams/insert).

## Implementado y comprobado en LiuCast

- URLs y canje de codigo/renovacion existentes en `liucast-auth`, con HTTPS
  fail-closed o HTTP exclusivamente loopback. Contratos locales, no cuentas reales.
- Retorno `/callback` GET acotado a 8 KiB de cabeceras y una fecha limite total
  mayor que cero y de hasta 300 segundos. Cancelacion con `AtomicBool` cubre
  espera, lectura incompleta y escritura. Solo escucha en IPv4 loopback.
- Validacion de state antes de aceptar codigo o denegacion; rechaza duplicados,
  ruta/metodo incorrectos, codigos vacios/control y encoding invalido. Una
  peticion invalida termina ese intento: aun no hay reintento nativo.
- Respuesta al navegador sin codigo/token, `Content-Length` real y `no-store`.
  Los errores HTTP del canje conservan el status pero no vuelcan el cuerpo;
  Debug de PKCE oculta el verifier. Scopes de token en cadena (Google) o array
  (Twitch) se conservan, y arrays malformados fallan explicitamente.
- Almacenes existentes: kernel keyring Linux (no Secret Service persistente
  de escritorio) y Credential Manager Windows. En este incremento no se
  leyeron ni escribieron almacenes reales en las pruebas; se usaron contratos
  en memoria. El codigo nativo guarda solo tras validar y si no se cancelo.
- `NativeOAuth` mantiene un unico worker. La captura/grabacion no necesita
  esperar su callback o canje. Cancelar descarta resultados tardios sin escribir
  credenciales; el worker retirado debe terminar antes de iniciar otro.
- Access/refresh se guardan juntos en una unica credencial JSON del almacen
  del sistema, no en un archivo. La lectura admite las claves separadas antiguas
  solo si no hay nueva credencial; no se borran al guardar. Una nueva autorizacion
  sin refresh no hereda el de otra cuenta; la renovacion conserva el refresh
  previo si el proveedor no devuelve uno rotado.

## Uso nativo y dependencia de escritorio

Una vez registrados los clientes propios (los IDs son publicos, no secretos):

Abrir `ui --blood-design`, F2 > CONFIGURAR CLIENT IDS PUBLICOS, o el acceso
equivalente del asistente F1. Clic selecciona Twitch/Google; Tab alterna,
Backspace borra, VACIAR CAMPO limpia el seleccionado. Enter/APLICAR valida
ambos IDs antes de cambiar configuracion; Esc conserva los anteriores.
Limite: 256 caracteres ASCII (letras/numeros/guion/punto/guion bajo) por ID.
Campo vacio deshabilita el proveedor; no elimina ni revoca tokens anteriores.
Mientras hay un intento OAuth no se permite abrir el formulario.

Los IDs solo se conservan en memoria durante esta sesion, no se escriben en
layout/configuracion y aplicarlos no abre browser, red ni almacen. No hay
soporte de portapapeles ni persistencia de estos IDs en este incremento.
No pegar secrets, tokens ni stream keys: el formulario no es un almacen
seguro ni verifica si una cadena aparentemente valida es realmente un ID.
Eventos de texto no se imprimen en el log UI; el borrador publico si se
presenta a Blood para dibujar los campos.

Como alternativa, para evitar volver a escribirlos al iniciar:

```bash
cargo run -p liucast-app -- ui --blood-design --twitch-client-id ID_PUBLICO --youtube-client-id ID_PUBLICO
```

Desde LOGIN, seleccionar proveedor abre el navegador del sistema y espera
el retorno, con PKCE S256 y state privado. YouTube pide `youtube.readonly` y
comprueba `channels.list?part=id&mine=true`; debe existir un canal. No solicita
scopes de creacion de emisiones ni acceso offline en este incremento.

- Linux x64/ARM64: utilidad opcional **gio** de GLib, escrita en C, version
  minima **2.50**, licencia **LGPL-2.1-or-later**; invocada como `gio open` para
  respetar el navegador predeterminado del escritorio. Host detectado: **2.90.3**,
  sin ejecutar una apertura. No se usa un script shell ni un navegador embebido.
  Ausencia/fallo se informa y no produce login. No es dependencia de grabacion.
- Windows x64/ARM64: `rundll32.exe url.dll,FileProtocolHandler`, utilidad del
  sistema Windows, bajo su licencia de sistema; sin paquete adicional.
- Lanzador con salida descartada, sin tokens/verifier en argumentos, plazo de
  10 s y limpieza de su proceso hijo especifico si no termina. No se instalaron
  utilidades, bibliotecas ni crates externos.

Esc cancela/cierra, salvo un borrado local ya confirmado (ver abajo). Cancelar callback es inmediato por polling; cancelar durante
el lanzador, DNS o una operacion TLS/canje no interrumpe esa operacion del OS:
se descarta el resultado cuando acaba. La escritura de una sola credencial se
hace al publicar el resultado en el hilo UI; su latencia nativa no se midio.
Headless, incluso con Client IDs, no inicia browser/captura/red/almacen.

## Vigilancia de sesiones nuevas

Login/renovacion validados y guardados, o restauracion validada sin escritura,
crean una sesion privada en memoria. `VALIDADA` significa comprobacion reciente,
no EN VIVO ni un permiso para emitir. No hay carga automatica del almacen al
arrancar. El reloj es monotonicamente acotado a la caducidad conocida y a
50 minutos desde la ultima validacion, no al momento tardio de publicacion UI.

La revision usa el mismo worker que login, con un GET validado (Twitch
`/validate`, YouTube `channels.list`) y sin browser, refresh grant ni escrituras
al almacen. Mientras esta pendiente no se inicia otro login/configuracion;
si el formulario ya estaba abierto, aplicar queda deshabilitado hasta acabar.
Caducar, fallar o cancelar la revision quita el estado verificado y conserva
la credencial del sistema; no hay reintentos automaticos en bucle.

Twitch aporta vigencia restante, que solo puede acortar el plazo anterior.
YouTube no aporta TTL en esa consulta: se conserva el plazo del canje; si no
vino, se exige una nueva comprobacion a los 50 minutos. Una comprobacion no
garantiza que el proveedor no revoque despues el token. Cambiar el Client ID
invalida el estado privado de ese proveedor, sin borrar credenciales. La
revalidacion no extiende un token caducado ni renueva su vida. Los tiempos de
canje/validacion se descuentan conservadoramente de la vigencia del login.

Contratos probados con reloj adelantado y respuestas de fixture; no se hizo
un ciclo real de 50 minutos con proveedor, navegador, llavero o ventana nativa.
No se promete cancelacion de DNS/TLS ni zeroization de strings en RAM.

## Borrar credenciales locales con confirmacion

F2 > BORRAR TWITCH LOCAL o BORRAR YOUTUBE LOCAL. No hace falta un Client ID
configurado ni se consulta el almacen para decidir si el control esta activo:
la pantalla dice **SI HAY TOKENS**, no inventa una cuenta conectada.
El modal queda bajo los monitores y bloquea los controles de fondo.
CONFIRMAR BORRADO LOCAL requiere clic explicito; Enter no confirma. Esc o
CANCELAR antes de confirmar no inicia trabajo ni borra credenciales.

La confirmacion inicia una sola tarea OAuth simultanea, fuera del hilo UI.
Retira inmediatamente el estado privado VALIDADA del proveedor; elimina su
credencial conjunta y sus dos claves OAuth legadas usando el backend existente.
No elimina stream keys, otro proveedor ni archivos, no abre navegador/red y
no usa una peticion de revocacion. Desde ese momento Esc no puede cancelar
ni deshacer la operacion; siempre se publica el resultado del worker.
Si ya hay login/revision/borrado pendiente, confirmar queda bloqueado.

Las tres eliminaciones no son una transaccion: el primer error puede dejar
claves restantes. Se informa **borrado local incompleto**, sin valores del
backend, y debe repetirse la confirmacion para reintentar; no se recupera
VALIDADA automaticamente. Ausencia de claves es idempotente en los contratos
y en la implementacion de los backends; estos ultimos no se ejecutaron aqui.
Fallo del worker tambien se informa como incompleto, nunca como exito.
No hay plazo duro para las llamadas del almacen ni zeroization garantizada;
cerrar el proceso mientras borra podria dejar una eliminacion parcial.

**La cuenta remota NO queda revocada**: puede seguir autorizada en el proveedor
y abierta en el navegador. Revocar permisos remotos desde LiuCast sigue
pendiente. Las pruebas usan exclusivamente almacen en memoria y un backend
de fallo inyectado; no se eliminaron credenciales reales del sistema.

## Restaurar una credencial local explicitamente

F2 > RESTAURAR TWITCH o RESTAURAR YOUTUBE, despues de configurar el Client ID
publico. Sin ID o mientras hay otro trabajo, el boton queda deshabilitado y
el modal explica el requisito. No se consulta el almacen al abrir LOGIN ni
automaticamente al iniciar; el boton no afirma que existan credenciales.

El worker carga solo la credencial conjunta o las claves legadas del proveedor
elegido y verifica identidad con las mismas consultas de la revision. No abre
navegador, no usa refresh grant, no escribe ni elimina credenciales, no afecta
PREVIEW/PROGRAM ni obtiene permisos de emision. Solo una tarea OAuth pendiente.
Al empezar retira el estado privado anterior de ese proveedor; VALIDADA vuelve
solo tras validacion y publicacion vigente. Esc descarta el resultado; si una
lectura del OS o DNS/TLS esta bloqueada, no la interrumpe de forma dura.

No hay credencial: mensaje explicito para autorizar mediante OAUTH. Error de
lectura/JSON, token vacio, rechazo de identidad o cancelacion conservan el
almacen y dejan la sesion sin verificar; no hay reintentos automaticos.
Una entrega tardia tampoco publica estado validado ni reescribe el almacen.
Las pruebas usan memoria, identidad de fixture y bloqueos acotados inyectados,
no cuentas ni llaveros reales.

La duracion relativa guardada nunca se rebasa desde el momento de restaurar:
se descarta antes de validar. Twitch verifica Client ID, usuario y TTL restante;
se descuentan conservadoramente los tiempos de consulta. YouTube verifica canal
propio, pero su respuesta no aporta TTL ni prueba que el token provenga del
Client ID configurado. Se exige otra comprobacion como maximo en 50 minutos,
sin prometer que no caduque o sea revocado antes. No se simula una renovacion.

## Renovacion explicita desde LOGIN

F2 > RENOVAR TWITCH/YOUTUBE, con Client ID configurado y sin otro trabajo.
La UI no consulta presencia de tokens para dibujar ni promete que haya refresh:
el modal explica el requisito. Sin credencial o refresh no se solicita el grant;
se informa que hay que autorizar con OAUTH. No hay lectura al iniciar,
renovacion automatica ni navegador como fallback. El login Google pide acceso
offline, pero el proveedor puede no entregar refresh en cada autorizacion.

`oauth_renewal` reutiliza `SystemOAuthClient::refresh`, el formulario HTTPS del
motor y la validacion de identidad nativa. Se descarta el plazo antiguo cargado.
La vigencia nueva queda acotada al minimo del grant actual y la identidad,
descontando conservadoramente los tiempos de grant/consulta. Si ambos omiten
TTL queda desconocida con comprobacion a 50 minutos, no una vida inventada.
YouTube sigue sin probar origen del Client ID mediante la consulta de canal.

Una rotacion no vacia reemplaza el refresh; si falta en la respuesta se conserva
el que produjo el grant, no el de otra cuenta. Antes de publicar se comprueba
vigencia y se guarda una sola credencial conjunta, como en login, en el hilo UI:
su latencia nativa sigue sin medirse. No se eliminan claves legadas ni stream
keys; PREVIEW/PROGRAM y otra sesion permanecen fuera del flujo.

Ausencia, rechazo, fallo de identidad, plazo vencido o cancelacion antes de
publicar no escriben ni muestran VALIDADA. Fallo del guardado no publica exito;
su atomicidad real depende del backend y no se ha probado. Esc descarta la
publicacion local, **no revierte un grant ni una rotacion remota**: el refresh
anterior conservado puede dejar de funcionar y exigir nueva autorizacion.
No hay reintentos en bucle ni garantia de interrupcion dura de almacen/DNS/TLS.

Pruebas de memoria y fixtures: rotacion/fallback, ambos proveedores y almacen
conjunto/legado, limites de TTL, grant/identidad/guardado fallidos, worker unico,
cancelacion antes/despues del grant y entrega tardia. No hay renovacion real
contra proveedores ni acceso al almacen del sistema durante estas pruebas.

## Stream keys manuales sin exponer el valor

F3 / STREAM KEYS, independiente del login. Twitch, YouTube y RTMP propio
escriben respectivamente sus claves en `org.liucast.LiuCast`, el servicio por
defecto de preflight/record-live. No se consulta el almacen al abrir ni para dibujar:
el formulario no afirma que ya exista una clave ni permite mostrarla.

El buffer privado solo acepta ASCII grafico, sin espacios/control, hasta 4096
bytes. Blood recibe destino, longitud, busy y una mascara truncada a 48 signos;
el valor nunca entra en Blood, snapshot, layout, status o capturas. Tab cambia destino
y descarta el buffer para evitar guardar en otro proveedor por accidente.
Backspace edita, VACIAR limpia, Enter/GUARDAR reemplaza solo la clave elegida.
No modifica OAuth, otra clave, PREVIEW/PROGRAM ni comienza una emision.

La escritura usa un unico worker del controlador y limpia el buffer UI antes
de arrancarlo. Confirmada, no es cancelable: Esc no deshace el guardado. Error
o fallo de arranque no confirma exito y exige reintroducir para reintentar.
No se garantiza rollback del backend real, zeroization ni tiempo duro de OS.
Se permite cerrar la ventana; terminar el proceso durante una escritura puede
dejar un resultado no confirmado. Cancelar antes no invoca el almacen.

El controlador captura caracteres residuales del mismo lote tras cancelar o
fallar la apertura, para que no entren en el inspector ni en Client IDs. El
modo de teclado se activa al abrir, antes del siguiente present; Win32 usa
WM_CHAR para texto sin duplicar digitos de KeyDown. X11 usa XLookupString para
respetar Shift/Lock, en lugar del keysym de indice cero. Se retiran trazas raw de
teclas/caracteres y se omiten InspectorChar/Backspace en los logs nativos.
Mientras el modal esta abierto se pausa el planificador OAuth; sus deadlines
siguen transcurriendo y sus badges no extienden vigencia.

OBTENER OAUTH esta deshabilitado por falta del scope/endpoint integrado; PEGAR,
por ausencia de puente de portapapeles. No se pide un secreto por CLI ni se
escribe en archivos. Guardado local no significa clave valida ni permiso de
emision: sigue pendiente RTMPS audiovisual contra servidor local.

Contratos con memoria y fallos inyectados, pruebas de teclas/clics y posiciones;
sin claves reales, ventanas nativas ni almacen OS real. Una captura de fixture
marcada SIN CLAVE REAL se exporta sin abrirla ni analizar imagenes.

## Pendiente para login validado en produccion y EMITIR

Probar el flujo completo con un registro y cuenta autorizados, navegador real,
TLS externo y almacen del OS. La UI aun no renueva ni restaura automaticamente
ni ofrece revocacion remota. Probar permisos denegados y puerto
ocupado desde ventana nativa; en memoria ya se comprueban cancelacion, rechazo
de validacion y fallo de guardado sin publicar exito. No introducir tokens, stream
keys ni secrets en archivos de layout, capturas, comandos con argumentos,
repositorio o mensajes de chat. No usar la CLI de canje con secretos en argv
como sustituto del flujo nativo.

La prueba audiovisual RTMPS contra un servidor **local** sigue siendo otra
condicion independiente para habilitar EMITIR. No se hicieron solicitudes
OAuth autenticadas, registros ni emisiones a plataformas reales.
