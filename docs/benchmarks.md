# Benchmark notes

## Stage 1 sparse time smoke measurement

The standalone benchmark compares the same single-claim safe-interval query
with the finite gap varied across three magnitudes. Each case performs 10,000
queries. It is a smoke measurement for dependence on tick distance, not a
release benchmark or a latency guarantee.

Command:

```sh
cargo bench -p interlock --bench sparse_time
```

Environment: Rust 1.99.1, `aarch64-apple-darwin`, macOS arm64, optimized Cargo
bench profile, default library features. One observed run:

| Tick gap | Queries | Total elapsed | Observed per query |
|---:|---:|---:|---:|
| 1,000 | 10,000 | 2,046,167 ns | 204 ns |
| 1,000,000,000,000 | 10,000 | 2,013,292 ns | 201 ns |
| 18,446,744,073,709,551,613 | 10,000 | 2,005,333 ns | 200 ns |

The run supports the intended structural property: safe-interval query work
tracks claim boundaries, not the numeric tick gap. It has no warmup, repeated
sample distribution, controlled CPU isolation, or allocation instrumentation;
the values must not be used as performance targets. Stage 6 will replace this
with the documented multi-workload benchmark report.
