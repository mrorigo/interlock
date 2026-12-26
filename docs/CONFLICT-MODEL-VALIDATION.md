# Conflict model validation record

## Passed checks

Commands run after the v2 replay and benchmark additions:

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- `cargo test --workspace --all-features`
- `cargo test --workspace --all-features --release`
- `cargo check -p interlock --no-default-features --features serde`
- `cargo check -p interlock --no-default-features --target wasm32-unknown-unknown`
- `cargo +1.85.0 test --workspace --all-features`
- `cargo +nightly fuzz check --fuzz-dir fuzz`
- `cargo doc --workspace --all-features --no-deps`
- `cargo package --offline -p interlock --allow-dirty`
- `cargo package --offline -p interlock-cli --allow-dirty --config 'patch.crates-io.interlock.path="crates/interlock"'`

The debug, release, and MSRV suites each passed with 60 library tests, 10 CLI
tests, and 15 doctests. Hybrid planner differential coverage includes 10,000
seeded exact-model cases. Both package commands verified the unpacked archives;
the CLI command resolves its unpublished `interlock` dependency to the
workspace crate for local verification.

Fuzz campaigns completed without findings on the current corpus:

| Target | Duration | Executions |
|---|---:|---:|
| `model_partitions` | 3 seconds | 416,245 |
| `cli_inputs` | 5 seconds | 144,761 |
| `model_transactions` | 10 seconds | 142,700 |
| `planner_verification` | 10 seconds | 357,793 |
| `hybrid_dtos` | 5 seconds | 379,637 |

CI now checks fuzz targets and runs a short partition smoke campaign. It also
verifies both crate archives, using the workspace-core patch for the CLI.

## Release limits

- Schema-v2 replay covers hybrid planning and authority registration/external
  occupancy lifecycle operations. It does not replay the full execution-gate
  lifecycle.
- Benchmarks cover scripted hybrid SIPP partition scale, unknown-span cases,
- resource sparse-time, large resource batches, external hybrid batches, and
  one live-gate authorization. They do not measure managed multi-owner hybrid
  batch commits or allocation/memory use; see
  `CONFLICT-MODEL-BENCHMARKS.md`.
- Both crates are aligned at `0.2.0`. The CLI archive verifies against the
  workspace core through a local Cargo patch because the core version is not
  published yet. Publication order is core, then CLI.

These are documented release limits. The v0.2.0 implementation remains
unpublished and untagged.

## P4 exit status

P4 implementation checks pass. Both package archives, the supported MSRV,
no_std/serde, selected WASM target, deterministic differential suite, fuzz
smokes, benchmark evidence, and version alignment are recorded above. The
listed release limits are explicit scope boundaries; no geometry adapter or
publication step is included.
