# Coordinator handoff

## Resolved: workspace pin now matches host Blood 0.0.30

- owner: `coordinator`
- crate/module: `crates/blood`, `blood/workspace.blood`
- reproduction:

```bash
unset BLOOD_TOOLCHAIN
cargo check --workspace --all-targets --locked
```

- expected: the pinned 0.0.30 toolchain builds with the default host compiler
- previous actual (pin 0.0.23): `blood: ../workspace.blood pins Blood 0.0.23, which is older than the minimum allowed checkout pin 0.0.30`

The workspace pin is now `0.0.30`. The old workaround `BLOOD_TOOLCHAIN=0.0.23` is no longer required.

Ready-to-land script: `qa/handoff/coordinator/repro-blood-default-toolchain.sh`
