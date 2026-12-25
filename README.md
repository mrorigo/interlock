# Interlock

Interlock is a deterministic Rust library for coordinating capacity-constrained
resources over logical time. Its first application is multi-agent traffic
planning, but its core model does not depend on robotics, geometry, a simulator,
storage, or a network protocol.

The implementation contract is [`docs/SPEC.md`](docs/SPEC.md), and the staged
delivery sequence is [`docs/PLAN.md`](docs/PLAN.md). The Stage 1 reservation
kernel provides checked interval and resource types, immutable snapshots,
atomic ledger transactions, capacity conflict witnesses, and safe interval
queries. Graph planning, managed coordination, batch planning, and the execution
gate are still planned work.

## Workspace

- `crates/interlock`: library, designed for `no_std + alloc`.
- `crates/interlock-cli`: standard-library JSON scenario runner, to be implemented
  alongside the specified DTOs and commands.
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

At this scaffold stage the CLI only reports that commands are not implemented.
No v0.1 feature-completeness or safety claim is made.
