# OAuth de escritorio: registros y estado real

Fuentes oficiales consultadas el 30-12-2026. Esta guia describe los registros
necesarios; **no afirma que el login nativo de LiuCast este conectado**.
Los botones Twitch/YouTube de la UI Blood permanecen deshabilitados y explican
que faltan el registro y el flujo nativo. No hay cuentas, tokens ni claves
de ejemplo utilizables, ni login simulado.

## Twitch

1. Registrar una aplicacion propia en la [consola de Twitch](https://dev.twitch.tv/console),
   con cuenta verificada y 2FA. No reutilizar el Client ID de otro programa.
2. Para una aplicacion distribuida de escritorio, usar **Client Type Public**
   y el flujo **Authorization Code con PKCE S256**. Twitch lo documenta para
   clientes publicos; en ese flujo no se incluye `client_secret`. No distribuir
   un secreto de cliente confidencial dentro del ejecutable.
3. Registrar exactamente la URI de retorno que use el programa. Propuesta
   para la futura integracion: `http://127.0.0.1:53682/callback`, coherente con
   el valor por defecto de la CLI existente. `LoopbackReceiver::bind_port`
   permite reservar ese puerto y falla explicitamente si ya esta ocupado;
   todavia no hay un consumidor de login UI que lo configure.
4. Pedir solo permisos usados. Para recuperar la clave de emision mediante
   Get Stream Key: `channel:read:stream_key`. Para chat, un incremento distinto
   debera elegir los permisos de sus endpoints concretos; no pedir correo,
   moderacion ni edicion del canal por defecto.
5. La futura sesion debe verificar `/validate` y mantener la comprobacion
   exigida por Twitch; renovar/revocar tokens y limpiar la sesion al desconectar.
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
4. Solicitar acceso offline solo para la funcion que necesite renovacion.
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
  leyeron ni escribieron almacenes reales; solo contratos en memoria anteriores.

## Pendiente antes de habilitar LOGIN y EMITIR

Configuracion publica del Client ID/retorno, navegador del sistema, un unico
worker por intento, cancelacion desde la UI, state/verifier privados fuera de
snapshots/ABI/logs, token validation, renovacion/desconexion y publicacion
atomica en el almacen seguro. Probar permisos denegados, puerto ocupado, TLS,
fallo de almacen y cuentas de prueba autorizadas. No introducir tokens, stream
keys ni secrets en archivos de layout, capturas, comandos con argumentos,
repositorio o mensajes de chat. No usar la CLI de canje con secretos en argv
como sustituto del flujo nativo.

La prueba audiovisual RTMPS contra un servidor **local** sigue siendo otra
condicion independiente para habilitar EMITIR. No se hicieron solicitudes
OAuth autenticadas, registros ni emisiones a plataformas reales.
