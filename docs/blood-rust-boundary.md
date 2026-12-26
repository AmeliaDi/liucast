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

- `blood/probe`: prueba de transporte/FFI en ambos sentidos, callbacks, hilos y
  traps. Es el único paquete que se enlaza actualmente con Rust.
- `blood/core`: reglas puras de layout y presentación con pruebas y lint. No se
  invoca desde Rust todavía; su incorporación al runtime exigirá una ABI de
  negocio versionada y casos dorados compartidos.

## Sonda actual

La sonda de Fase 0 ejercita las dos direcciones de llamada:

- Rust → Blood: `liucast_blood_probe` recibe un payload y un búfer de salida.
- Blood → Rust: `Host.emit` invoca `liucast_host_emit` con el payload original.
- Blood devuelve el payload invertido para demostrar que no es una simple
  llamada local dentro de Rust.

El paquete de la sonda se compila con `toolchain: "0.0.23"`. Linux usa un
`staticlib` para el objetivo nativo. Windows usa un `cdylib` cargado mediante
`LoadLibraryW` y `GetProcAddress`, porque el backend actual de Blood no emite
`staticlib` para Windows. `LIOCAST_BLOOD_SKIP_BUILD=1` omite la generación de la
biblioteca nativa en compilaciones cruzadas; en Windows el cargador dinámico
sigue compilándose y comprueba los símbolos al cargar.

El compilador instalado corresponde a `compiler #304e45c1` y el archivo de
toolchain tiene SHA-256
`22bc7b4896607dfc0d69dab91db54416b94367b81646e77d12054f682866ec9a`.

No debe afirmarse que la DLL de Windows o la biblioteca de Linux/ARM64 se han
validado en ejecución si solo se ejecutó `cargo check`. La entrada `probe` es la
única que se enlaza actualmente; las funciones puras de `blood/core` tienen
pruebas propias pero aún no forman parte de la ABI de negocio.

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