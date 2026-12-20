# `analyse-bloomery`

Thin composition wrapper that builds Bloomery's unified `analyse.wasm` by linking three standalone repositories without adding Cost or Attention dependencies to `sabi`:

- `sabi` (`sabi-analyse-driver` + `register_after_analysis_hook`)
- `sabi-cost` (`sabi-cost-rustc`)
- `sabi-attention` (`sabi-attention-pass`)

Plain builds (without `SABI_EMIT_COST` or `SABI_EMIT_ATTENTION`) pay zero analysis overhead. When Bloomery's `plan_crate_graph` sets `SABI_EMIT_COST=1` and `SABI_EMIT_ATTENTION=1`, a single `rustc` pass verifies `#[cost(...)]` claims and emits `<crate>.cost.ledger`, `<crate>.cost.survey`, and `sabi-attention.json` into `AnalyseResult.outputs`.

## Building

```bash
./tools/analyse-bloomery/build.sh \
    --sabi /path/to/sabi \
    --sabi-cost /path/to/sabi-cost \
    --sabi-attention /path/to/sabi-attention
```

Pass `--check` to run a fast native `cargo check` instead of compiling `wasm32-wasip1`.

The resulting binary lands at `tools/analyse-bloomery/target/wasm32-wasip1/release/analyse.wasm`. Place it alongside `emit.wasm` and `link.wasm` from the matching Sabi release and launch Bloomery with `--sabi.programs-dir <dir> --sabi.sysroot-bundle <sysroot.bundle.gz>`.
