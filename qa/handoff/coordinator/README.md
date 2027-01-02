# Coordinator handoff

## Bug: default Blood 0.0.30 rejects workspace pin 0.0.23

- owner: `coordinator`
- crate/module: `crates/blood`, `blood/workspace.blood`
- reproduction:

```bash
unset BLOOD_TOOLCHAIN
cargo check --workspace --all-targets --locked
```

- expected: the pinned 0.0.23 toolchain builds, as in the recorded baseline
- actual: `blood: ../workspace.blood pins Blood 0.0.23, which is older than the minimum allowed checkout pin 0.0.30`

Workaround used for this QA pass: `BLOOD_TOOLCHAIN=0.0.23`.

Ready-to-land script: `qa/handoff/coordinator/repro-blood-default-toolchain.sh`
