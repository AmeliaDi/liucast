# Migración A — lógica pura a Blood

Rama: `mig-a-pura`. Worktree: `wt-mig-a-pura`. Fecha: 2027-01-01.

Alcance: grafo, nodos, configuración y presets. No se tocó UI, sondas,
`crates/blood`, manifiestos ni `PROGRESO.md`.

## Distinción de estado

| Pieza | Estado |
|---|---|
| Pruebas de congelación Rust (`liucast-graph`, `liucast-core`) | **probado** |
| `blood check/test/lint` del workspace Blood | **probado** (68 tests) |
| Comparación de salidas Blood vs casos congelados Rust | **probado** (mismas tablas y presets) |
| Microbench Blood `-O3` y Rust `--release` | **probado** en este host Linux x64 |
| Cambio del llamador Rust a Blood | **pendiente** (falta ABI del coordinador) |
| Quitar la ruta Rust | **pendiente** (Blood aún no es el camino de producción) |
| `cargo check --workspace --all-targets --locked` | **probado** |
| Windows / ARM64 en ejecución | **sin probar** |
| JSON `.lcg`, disponibilidad en vivo, miniaturas, runner | se queda en Rust; overflow JSON **probado** |
| Bugs QA de encoding/core/graph | **probado** |

## Líneas de producción (`xtask loc`)

| | Baseline pedido | Este corte |
|---|---:|---:|
| Rust | 76251 | 76257 |
| Blood | 2460 | 2857 |
| Assembly | 0 | 0 |
| Blood % | 3,125 % | 3,611 % |

No se inflaron líneas ni se duplicó el camino de producción: Rust sigue
siendo el llamador. Blood replica las reglas para poder conmutar cuando
exista ABI.

## Módulos intentados

### Nodos, puertos y conversiones — Blood escrito, Rust conservado

Archivo: `blood/core/nodes.blood`.

Reglas puras portadas: códigos de payload/códec, `declared_conversion`,
`resolve_conversion`, firmas de puertos por familia/variante, `parse_kind`,
disponibilidad nominal (con bandera Linux, sin `cfg` de Blood), política
de drop, clamp de lienzo, `port_xy`, validación de longitud de parámetros.

Salidas comparadas con los tests congelados de `crates/graph`.

Rendimiento (mismo host):

- Blood `bench_declared_conversion`: mediana **2,44 ns/iter** (`blood bench`, -O3).
- Rust `declared_conversion` release + `black_box`: **6,2 ns/op** (200000 lookups).

Blood no es más lento. No se conmutó el llamador: `crates/graph` no puede
invocar un mensaje nuevo sin wrapper en `crates/blood` ni despacho en las
sondas.

### Configuración y geometría de `liucast-core` — Blood escrito, Rust conservado

Archivo: `blood/core/config.blood`.

`SourceKind`, esquema `rtmp`/`rtmps` (solo longitud del id de credencial,
nunca el secreto), `Rect::{contains,intersection,clamp_to,fit_within,snap}`.

- Blood `bench_rect_snap`: **0,67 ns/iter**.
- Rust `Rect::snap` release + `black_box`: **5,4 ns/op**.

`liucast-core` es `no_std` y no depende de `liucast-blood`. Añadir esa
dependencia exige cambiar `Cargo.toml`, fuera de este corte.

Contraejemplo mínimo para no migrar `Scene`/`Source` mutables: el dueño
del `Vec` y de los `String` de nombre es el host; Blood no debe poseer el
modelo editable de la UI.

### Presets — Blood escrito, Rust conservado

Archivo: `blood/core/presets.blood`.

Nombres `16:9-twitch`, `dual-16x9-9x16`, `local-mkv-1min` y topología
empaquetada (ids, familia, variante, x, y, subgrafo, aristas). Los títulos
siguen en Rust.

- Blood `bench_preset_emit`: **3,06 ns/iter**.

`Graph::preset` sigue construyendo el `Graph` Rust porque el editor y el
JSON necesitan títulos, subgraphs compuestos y validación completa.

### Grafo / DAG — ya estaba en Blood

`blood/engine/dag.blood` ya ordena, alcanza, degrada y compila el DAG
(ABI v1–v43). Este corte no cambió `widget_*`, `shade` ni helpers de
medios. Los fallbacks Rust de topología se quedan: cubren builds sin
runtime Blood.

### Codificación — se queda en Rust

`crates/encoding` (JSON, Base64, URL, binario) es `no_std` y no tiene
dependencia Blood. El JSON del grafo debe seguir siendo byte-idéntico
(`schema_version`, orden de campos, omisión de `params` vacíos). Un
segundo serializador duplicaría el contrato.

Contraejemplo: `{"schema_version":1,...}` legado sin `params` de nodo
debe reemitirse igual; cualquier divergencia rompe `.lcg` y los tests
existentes. No se relajaron esas pruebas.

## Lo que se queda en Rust y por qué

- `node_availability`: consulta captura/plataforma/transporte; no es pura.
- Miniaturas y `GraphRunner`: buffers de píxeles; la ABI de planificación
  no recibe frames.
- Mutación del grafo (`add_node`, `connect`, historial): estado heap del
  host. Blood puede validar topología empaquetada, no poseer el editor.
- Fallback de topología si Blood no está disponible.
- JSON / `.lcg` / OBS sidecar.

## ABI pedida al coordinador

No se editaron sondas, `crates/blood` ni `build.rs`. Hasta que existan
estos puntos, los llamadores Rust no cambian.

1. `crates/blood/build.rs`: `rerun-if-changed` de
   `blood/core/nodes.blood`, `config.blood`, `presets.blood`.
2. Despacho en `blood/probe/probe.blood` **y** `blood/probe-win/probe.blood`
   sobre `liucast_blood_dag_order_v1` (planificación, no UI), **antes** del
   fallback a `liucast_dag.order`:
   - **v44** `liucast_nodes.conversion_abi`:
     entrada `[44, from_payload, to_payload]`, salida `[44, conversion]`
     (`255` = no declarada).
   - **v45** resolve:
     `[45, out_kind, out_codec, out_payload, in_kind, in_codec, in_payload]`
     → `[45, status, conversion]` con status 0 ok, 1 kind, 2 codec, 3 undeclared.
   - **v46** preset:
     `[46, preset_id]` → `[46, nodes, edges, filas de nodo ×6, aristas ×4]`.
     `preset_id` 1 twitch, 2 dual, 3 local.
   - **v47** params: `[47, key_len, value_len]` → `[47, ok]` (`ok` 0/1).
   - **v48** disponibilidad nominal:
     `[48, family, variant, linux]` → `[48, 0 live / 1 contract / 2 unavailable]`.
3. Wrappers Rust en `crates/blood` (`dag_declared_conversion`, etc.).
4. Si se conmuta `liucast-core`: añadir dependencia `liucast-blood` en
   `crates/core/Cargo.toml` (hoy prohibido en este corte).
5. Mensajes de geometría de `Rect` (f64) no caben en la ABI `u32` actual;
   haría falta un mensaje propio o cuantizar. Mientras tanto la geometría
   Blood queda como oráculo de tests.

Ningún mensaje propuesto lleva secretos, tokens, frames ni audio.

## Pruebas ejecutadas

- `cargo test -p liucast-graph -p liucast-core -p liucast-encoding --locked`
- `cargo check --workspace --all-targets --locked`
- `blood check && blood test && blood lint` (workspace Blood)
- `blood bench core` (3 benches nuevos)
- `cargo run -p xtask -- loc`

## Bugs QA (handoff)

Cinco fallos aterrizados en los crates dueños, sin relajar pruebas previas.
Los llamadores de producción siguen en Rust; no se cableó ABI nueva.

| Bug | Esperado | Estado |
|---|---|---|
| `parse_json("1e999")` | `Err` (no `Number(inf)`) | **probado** |
| `base64_decode("Zh==")` | `Err` (bits de pad no canónicos) | **probado** |
| `StreamTarget` `rtmp://` | `InvalidUrl` | **probado** |
| `Rect::clamp_to` con `x=NaN` | coordenadas finitas | **probado** |
| `from_json` con `x=1e20` | rechazo, sin clamp silencioso a 492 | **probado** |

`blood/core/config.blood` alinea el oráculo de esquema RTMP y de clamp
finito. `move_node` sigue acotando al lienzo; la carga JSON ya no acepta
coordenadas fuera de `[0, GRAPH_MAX_*]`.

Pruebas de este corte: encoding 8, core 9, graph 49; `cargo check --workspace --all-targets --locked`; `blood test core`.

## Commits locales

Ver `git log`. Sin push ni merge.

## Pendiente

- Coordinador: ABI v44–v48, wrappers y `build.rs`.
- Conmutar llamadores solo después de esa ABI, revalidar y entonces
  retirar tablas Rust duplicadas.
- Runtime Windows/ARM64.
- Serialización JSON: permanece en Rust.
