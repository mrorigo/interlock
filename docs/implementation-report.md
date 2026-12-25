# Implementation report

## Stage status

Stages 0–5 are implemented. Stage 6 adds integration guidance, release checks,
fuzz targets, coverage data, and broader benchmark evidence. The report names
the remaining limits directly.

## Stage 6 changes

- Added `docs/integration.md` for the library lifecycle, batch usage, execution
  authorization, evidence trust boundary, and process restart behavior.
- Added a README quick start and links to the integration and model guides.
- Added three fuzz targets: ledger transaction invariants, planner result
  verification, and CLI scenario, batch, and replay input validation.
- Moved the versioned serde wire DTOs into the library's optional `serde`
  feature. The CLI uses these shared DTOs and retains checked conversion into
  validated graph, ledger, and planner types.
- Added CI checks for release tests, WASM `no_std`, Rust 1.85, and fuzz-target
  compilation.
- Expanded `benches/workloads.rs` to cover uniform and fully overlapping
  same-owner ledger claims, sparse gaps, a long corridor, a partially reserved
  directed grid, warehouse batches through 1,000 owners, execution authority,
  parallel edges, and budget exhaustion.
- Added benchmark results and limitations in `docs/benchmarks.md`.
- Added both license texts to each publishable crate and a version requirement
  for the CLI's dependency on `interlock`.
- Replaced stage-based fixture names and removed source comments that described
  implementation timing.

## Verification

Recorded environment: Rust 1.99.1 on `aarch64-apple-darwin`; Rust 1.85.0 and
nightly 1.103.0 are installed. The WASM target is installed. Benchmark details
and measurements are in `docs/benchmarks.md`.

The following gates passed:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo test -p interlock --no-default-features
cargo check -p interlock --no-default-features --features serde
cargo doc --workspace --all-features --no-deps
cargo test --workspace --all-features --release
cargo +1.85.0 test --workspace --all-features
cargo check -p interlock --no-default-features --target wasm32-unknown-unknown
cargo bench -p interlock --bench workloads
cargo +nightly fuzz check
```

Workspace tests ran 45 library tests, 6 CLI integration tests, and 11
doctests. Release and MSRV runs passed the same inventory. Three 30-second
fuzz sessions completed without a crash:

| Target | Executions |
|---|---:|
| `model_transactions` | 481,009 |
| `planner_verification` | 1,079,656 |
| `cli_inputs` | 1,133,056 |

Coverage from `cargo +nightly llvm-cov --workspace --all-features --summary-only`
is 87.74% of lines and 84.40% of regions. The CLI binary accounts for most
uncovered lines because the integration suite does not exercise every command
error and output branch. This is a measurement, not a release threshold.

Both packages pass `cargo package --offline` verification. The CLI package
verification uses a temporary Cargo patch to resolve its `interlock` dependency
to the sibling workspace crate:

```sh
cargo --config 'patch.crates-io.interlock.path="crates/interlock"' package --offline -p interlock-cli --allow-dirty
```

This verifies the package archive against the local library source. Publishing
the CLI still requires publishing the matching `interlock` version first.

## Remaining evidence limits

1. Fuzz runs were short smoke sessions, not sustained fuzz campaigns. The CLI
   target exercises typed DTO parsing, model construction, and replay handling;
   it does not fuzz output serialization or every command-line process path.
2. The benchmark includes sparse and heavily overlapping ledgers, a reserved
   grid, and batches through 1,000 owners. It does not compare indexed and
   reference planners, separate every batch phase, or measure allocation count
   and peak memory. Results are one-run observations on a shared machine, not
   performance targets.
3. Package archives verify locally. Registry publication and verification
   against the published dependency graph have not been performed. The CLI
   package must follow the matching library version on crates.io.
4. The full gate list passed from a detached worktree at `9c958a1`, including
   formatting, Clippy, workspace/no_std/release/MSRV tests, WASM, both package
   verifications, fuzz-target compilation, and the benchmark harness. The
   machine's Homebrew Cargo/Rust binaries do not select installed rustup
   targets automatically, so isolated WASM and nightly commands selected the
   matching rustup `rustc` explicitly. The benchmark exited successfully; its
   toolchain emitted a non-fatal `rust-objcopy` debug-stripping warning.

## Release scope

Interlock is a deterministic, process-local coordination library over a
modeled resource and time domain. Execution evidence is supplied by the
integrator and is trusted input. Locks are not durable across process restart;
the library does not claim physical safety, distributed fencing, real-time
behavior, or global route optimality. WASM compilation checks a selected
`no_std` build, not runtime support for every target environment.

Stage 6 implementation and local evidence are complete. Remaining publication,
long-run fuzzing, and memory-measurement limits are stated above.
