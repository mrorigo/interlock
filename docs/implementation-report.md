# Implementation report

## Stage status

Stages 0–5 are implemented and have committed coverage in the repository. Stage
6 adds integration guidance, benchmark reporting, and release checks. The
acceptance evidence below records what this checkout can verify.

## Stage 6 changes

- Added `docs/integration.md` with the library lifecycle, batch usage, execution
  authorization, evidence trust boundary, and process restart behavior.
- Added a README quick start and links to the integration and model guides.
- Added `benches/workloads.rs`, a reproducible CSV harness for ledger
  replacement and safe queries, sparse gaps, single-agent search, warehouse
  batches, execution authority, parallel edges, and budget exhaustion.
- Added `docs/benchmarks.md` with one recorded run and its limitations.
- Extended CI with release-mode tests, a WASM `no_std` check, and Rust 1.85
  MSRV tests.
- Removed dated compliance headers from Rust files. Source comments and names
  should describe behavior and purpose, not implementation dates or stages.

## Verification

The recorded environment is Rust 1.99.1 on `aarch64-apple-darwin`. The WASM
target and Rust 1.85.0 toolchain are installed. The benchmark command and
results are in `docs/benchmarks.md`.

Required local gates:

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
```

Results for this change:

- Formatting, strict Clippy, workspace tests, `no_std` tests, `no_std + serde`,
  documentation, release tests, MSRV tests, WASM `no_std`, and the benchmark
  harness all passed.
- Workspace tests ran 45 library tests, 6 CLI integration tests, and 11
  doctests. Release and MSRV runs passed the same test inventory.
- `cargo package --list --offline -p interlock --allow-dirty` and
  `cargo package --no-verify --offline -p interlock --allow-dirty` passed.
  Both license texts are included in the package. Cargo warned that examples
  and benchmarks outside the crate directory are not included in the package;
  they are repository examples and benchmark sources, not library runtime
  dependencies.
- The online package preparation attempt could not resolve `index.crates.io`.
  An actual registry upload or online package verification was not performed.

## Deviations and remaining evidence gaps

1. The repository has deterministic differential and state-machine test
   coverage, including 10,000 seeded planner cases, but no dedicated fuzz
   targets were added or run. `cargo-fuzz` and LLVM coverage tools are not
   installed in the current environment. This leaves long-running mutation
   fuzzing and a line-coverage percentage unverified.
2. The benchmark covers representative core paths but does not yet include
   overlapping same-owner ledger replacement, dense boundary fragmentation,
   generated grid/branching maps, indexed-versus-reference planner comparisons,
   500/1,000-owner fleet cases, or separate phase timings for model
   construction, planning, and commit. Allocation counts and peak memory are
   not measured. The report labels the included end-to-end workloads and does
   not present them as performance targets.
3. Package contents and the offline package archive were checked. A clean
   checkout run and online registry verification remain outstanding.

## Release scope

Interlock is a deterministic, process-local coordination library over a
modeled resource and time domain. Execution evidence is supplied by the
integrator and is trusted input. Locks are not durable across process restart;
the library does not claim physical safety, distributed fencing, real-time
behavior, or global route optimality. WASM compilation checks a selected
`no_std` build, not runtime support for every target environment.

Stage 6's code and local quality gates are complete. Release readiness still
depends on deciding whether the documented fuzzing, benchmark breadth, memory
measurement, clean-checkout, and online package verification gaps are
acceptable.
