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

## Workspace

- `crates/interlock`: library, designed for `no_std + alloc`.
- `crates/interlock-cli`: standard-library JSON `validate`, `plan`, `batch`, and
  `replay` commands.
- `tests/fixtures`: versioned JSON scenarios and expected canonical results.
- `examples`: runnable integration examples added as capabilities are delivered.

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

The coordinator owns its ledger and graph. Stationary and retirement evidence
are trusted application assertions, not sensor certificates. Its ledger tracks
current and future commitments; applications that need immutable history retain
commit receipts and observations externally.
