# Benchmark report

## Reproduction

Run the workload suite with:

```sh
cargo bench -p interlock --bench workloads
```

The harness writes CSV to standard output. It uses 31 measured samples per
case, reports nearest-rank-interpolated p50/p95/p99 and maximum latency, and
records mean logical operations, successful samples, budget exhaustion count,
and approximate logical operation throughput at p50. There is no separate
warmup phase. The system allocator is used, but allocation counts and peak
memory are not instrumented.

Recorded environment: Rust 1.99.1, `aarch64-apple-darwin`, macOS arm64,
optimized Cargo bench profile, default `interlock` features. These are one-run
observations on a shared developer machine, not service-level targets or
cross-machine comparisons. The seed shown in case parameters is `0x5eed` where
the workload uses seeded input; deterministic model constructors need no RNG.

## Results

Latency values are nanoseconds. Throughput is logical operations per second;
its numerator is the workload's own operation counter, so it is only comparable
within a workload family.

| Workload | Parameters | p50 | p95 | p99 | max | Ops | Success | Exhausted | Ops/s |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Ledger replacement | 1k claims, 1 resource | 474084 | 582499 | 616957 | 624208 | 1000 | 31/31 | 0 | 2109330 |
| Ledger query | 1k claims, 1 resource | 557625 | 698750 | 768579 | 791042 | 1000 | 31/31 | 0 | 1793319 |
| Ledger replacement | 1k claims, 100 resources | 103958 | 131812 | 156695 | 164333 | 1000 | 31/31 | 0 | 9619269 |
| Ledger query | 1k claims, 100 resources | 4750 | 6645 | 10278 | 11791 | 10 | 31/31 | 0 | 2105263 |
| Ledger replacement | 1k claims, 1k resources | 137416 | 170313 | 199667 | 210542 | 1000 | 31/31 | 0 | 7277172 |
| Ledger query | 1k claims, 1k resources | 500 | 854 | 1695 | 1958 | 1 | 31/31 | 0 | 2000000 |
| Ledger replacement | 10k claims, 1 resource | 2461083 | 3437250 | 3923808 | 4056583 | 10000 | 31/31 | 0 | 4063251 |
| Ledger query | 10k claims, 1 resource | 2615041 | 2802125 | 2924237 | 2935875 | 10000 | 31/31 | 0 | 3824031 |
| Ledger replacement | 10k claims, 100 resources | 868584 | 933979 | 956720 | 962958 | 10000 | 31/31 | 0 | 11512991 |
| Ledger query | 10k claims, 100 resources | 21458 | 33417 | 41970 | 44083 | 100 | 31/31 | 0 | 4660266 |
| Ledger replacement | 10k claims, 1k resources | 830834 | 865000 | 884987 | 893500 | 10000 | 31/31 | 0 | 12036098 |
| Ledger query | 10k claims, 1k resources | 3125 | 3916 | 7541 | 9041 | 10 | 31/31 | 0 | 3200000 |
| Ledger replacement | 100k claims, 1 resource | 25076000 | 26457667 | 26913825 | 26991625 | 100000 | 31/31 | 0 | 3987876 |
| Ledger query | 100k claims, 1 resource | 26739167 | 27510250 | 27656995 | 27719458 | 100000 | 31/31 | 0 | 3739832 |
| Ledger replacement | 100k claims, 100 resources | 10604125 | 11005812 | 11730499 | 12032500 | 100000 | 31/31 | 0 | 9430292 |
| Ledger query | 100k claims, 100 resources | 220375 | 262854 | 297754 | 311542 | 1000 | 31/31 | 0 | 4537719 |
| Ledger replacement | 100k claims, 1k resources | 10238625 | 10639125 | 11306437 | 11592000 | 100000 | 31/31 | 0 | 9766936 |
| Ledger query | 100k claims, 1k resources | 21458 | 26250 | 57787 | 71250 | 100 | 31/31 | 0 | 4660266 |
| Sparse time | gap 1k, one claim | 292 | 500 | 1108 | 1333 | 2 | 31/31 | 0 | 6849315 |
| Sparse time | gap 1e12, one claim | 334 | 416 | 445 | 458 | 2 | 31/31 | 0 | 5988023 |
| Sparse time | gap `u64::MAX - 2`, one claim | 334 | 416 | 445 | 458 | 2 | 31/31 | 0 | 5988023 |
| Single-agent line | 101 nodes, 100 edges | 150041 | 204666 | 236062 | 245750 | 702 | 31/31 | 0 | 4678721 |
| Warehouse batch | 20 independent owners | 600125 | 702291 | 765791 | 791416 | 180 | 31/31 | 0 | 299937 |
| Warehouse batch | 100 independent owners | 12636416 | 12839937 | 13105683 | 13216584 | 900 | 31/31 | 0 | 71222 |
| Execution authority | one owner, delayed tick | 9167 | 14833 | 23395 | 26958 | 2 | 31/31 | 0 | 218173 |
| Adversarial parallel edges | 100 edges, successor budget 10k | 31208 | 37750 | 47941 | 50292 | 504 | 31/31 | 0 | 16149705 |
| Budget exhaustion | 100 edges, successor budget 0 | 3000 | 3458 | 3587 | 3625 | 6 | 0/31 | 31 | 2000000 |

Ledger replacement measures cloning the prepared ledger plus a one-claim
transaction. Safe query excludes catalog and ledger setup. Batch timing includes
model construction, proposal, and commit. Execution-authority timing includes
model construction, registration, planning, commit, authorization, and arrival.
Planner rows time planning against prebuilt snapshots. The budget-exhaustion
case deliberately exercises rejection on every sample.

The sparse-time cases show similar query latency across gaps spanning almost
the full `u64` domain, consistent with work depending on claim boundaries
rather than enumerating ticks. Batch cost grows substantially between 20 and
100 owners; this harness does not isolate construction, planning, or commit, so
the numbers do not identify which phase dominates. Allocation and memory costs
remain unmeasured.

## Earlier smoke measurement

The initial sparse-time smoke run is retained here as historical context. It
performed 10,000 single-claim queries per gap without repeated sample
distribution. The measurements support the same structural property but are
not directly comparable with the workload harness above.

| Tick gap | Queries | Total elapsed | Observed per query |
|---:|---:|---:|---:|
| 1,000 | 10,000 | 2,046,167 ns | 204 ns |
| 1,000,000,000,000 | 10,000 | 2,013,292 ns | 201 ns |
| 18,446,744,073,709,551,613 | 10,000 | 2,005,333 ns | 200 ns |
