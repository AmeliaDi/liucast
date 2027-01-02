# QA módulos (`qa-modulos`)

Worktree: `/home/marcy/Desktop/liucast test/wt-qa-modulos`

Estas pruebas no forman parte del workspace de producción. Ejecutar desde la raíz:

```bash
export BLOOD_TOOLCHAIN=0.0.23
cargo test --offline --manifest-path qa/Cargo.toml --tests --no-fail-fast -- --test-threads=1
cargo run --offline --manifest-path qa/Cargo.toml --bin qa-probe
```

Los tests de `qa/tests/` describen el contrato esperado. En este snapshot
fallan a propósito: son la reproducción entregable a cada dueño.

Handoff:

- `qa/handoff/mig-a-pura/`
- `qa/handoff/mig-b-media/`
- `qa/handoff/coordinator/`
