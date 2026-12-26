# Interlock

Interlock is a deterministic Rust library for coordinating capacity-constrained
resources over logical time. Its first application is multi-agent traffic
planning, but its core model does not depend on robotics, geometry, a simulator,
storage, or a network protocol.

The implementation contract is [`docs/SPEC.md`](docs/SPEC.md), and the staged
delivery sequence is [`docs/PLAN.md`](docs/PLAN.md). The Stage 1 reservation
kernel provides checked interval and resource types, immutable snapshots,
atomic ledger transactions, capacity conflict witnesses, and safe interval
queries. Stage 2 adds validated graphs, deterministic SIPP, an independent plan
verifier, and the version 1 single-plan JSON CLI. Managed coordination, batch
planning, and replay are available. Stage 3 added the managed coordinator for
registered stationary owners, atomic plan replacement, explicit retirement,
and restricted external block changes. Stage 4 adds prioritized batch planning
with temporary holds, shared work budgets, explicit alternate orders, atomic
commit, and semantic replay traces.
Stage 5 adds a process-local execution gate with non-expiring live locks,
scheduled grants, arrival confirmation, quarantine, explicit recovery, and a
combined authority that commits coordinator and gate changes together.

## Workspace

- `crates/interlock`: library, designed for `no_std + alloc`.
- `crates/interlock-cli`: standard-library JSON `validate`, `plan`, `batch`, and
  `replay` commands, plus the deterministic `interlock-warehouse` scenario
  generator.
- `tests/fixtures`: versioned JSON scenarios and expected canonical results.
- `examples`: runnable integration examples added as capabilities are delivered.

## Quick start

Run the documented single-plan scenario:

```sh
cargo run -p interlock-cli -- plan tests/fixtures/minimal_plan.json
```

Generate a deterministic warehouse batch scenario and run it:

```sh
cargo run -p interlock-cli --bin interlock-warehouse -- 8 12 6 > warehouse.json
cargo run -p interlock-cli -- batch warehouse.json
cargo run -p interlock-cli -- replay tests/fixtures/hybrid_replay.json
```

The Rust API walkthroughs are in [`docs/integration.md`](docs/integration.md).
The approved temporal conflict-model contract and migration notes are in
[`docs/CR-CONFLICT-MODEL.md`](docs/CR-CONFLICT-MODEL.md) and
[`docs/MIGRATION-V0.2.md`](docs/MIGRATION-V0.2.md). One-run hybrid and sparse
time benchmark evidence is in [`docs/CONFLICT-MODEL-BENCHMARKS.md`](docs/CONFLICT-MODEL-BENCHMARKS.md),
with release check results in [`docs/CONFLICT-MODEL-VALIDATION.md`](docs/CONFLICT-MODEL-VALIDATION.md).

The library defaults to the `std` feature. Use `--no-default-features` to check
the core's `no_std + alloc` configuration. The optional `serde` feature is for
versioned data exchange and must not bypass model validation.

## Build checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo test -p interlock --no-default-features
cargo check -p interlock --no-default-features --features serde
cargo doc --workspace --all-features --no-deps
```

See [`docs/model.md`](docs/model.md) for the versioned scenario format and CLI
result contract. The planner is bounded by caller budgets and configured model
limits; it makes no global infeasibility claim beyond its modeled single-agent
request and horizon.

The coordinator owns its ledger and graph. Stationary, retirement, arrival, and
recovery evidence are trusted application assertions, not sensor certificates.
The execution gate retains live locks until explicit evidence releases them;
passing a planned arrival time never releases a lock. Applications that need
durable history or process restart recovery must build those controls outside
this in-memory authority and reconstruct occupancy from trusted evidence before
issuing new grants. This model makes no physical safety or distributed fencing
claim.
