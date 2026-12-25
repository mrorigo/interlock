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
cross-machine comparisons. Inputs are deterministic; no random seed is needed.

## Results

Latency values are nanoseconds. Throughput is logical operations per second;
its numerator is the workload's own operation counter, so it is only comparable
within a workload family.

| Workload | Parameters | p50 ns | p95 ns | p99 ns | max ns | Ops | Success | Exhausted | Ops/s |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Ledger replacement | claims=1000, resources=1, distribution=uniform_sparse | 387958 | 461375 | 493225 | 505750 | 1000 | 31/31 | 0 | 2577598 |
| Ledger safe query | claims=1000, resources=1 | 424125 | 483979 | 542753 | 564166 | 1000 | 31/31 | 0 | 2357795 |
| Ledger replacement | claims=1000, resources=100, distribution=uniform_sparse | 83709 | 109666 | 127199 | 132500 | 1000 | 31/31 | 0 | 11946146 |
| Ledger safe query | claims=1000, resources=100 | 3541 | 4104 | 5400 | 5875 | 10 | 31/31 | 0 | 2824060 |
| Ledger replacement | claims=1000, resources=1000, distribution=uniform_sparse | 112541 | 126021 | 151054 | 160917 | 1000 | 31/31 | 0 | 8885650 |
| Ledger safe query | claims=1000, resources=1000 | 333 | 583 | 1129 | 1292 | 1 | 31/31 | 0 | 3003003 |
| Ledger replacement | claims=10000, resources=1, distribution=uniform_sparse | 2373917 | 2835499 | 3140024 | 3241000 | 10000 | 31/31 | 0 | 4212447 |
| Ledger safe query | claims=10000, resources=1 | 2705959 | 2860187 | 2876371 | 2878709 | 10000 | 31/31 | 0 | 3695547 |
| Ledger replacement | claims=10000, resources=100, distribution=uniform_sparse | 890083 | 939374 | 945974 | 946000 | 10000 | 31/31 | 0 | 11234907 |
| Ledger safe query | claims=10000, resources=100 | 23625 | 25479 | 35658 | 39708 | 100 | 31/31 | 0 | 4232804 |
| Ledger replacement | claims=10000, resources=1000, distribution=uniform_sparse | 882833 | 917229 | 934534 | 940834 | 10000 | 31/31 | 0 | 11327170 |
| Ledger safe query | claims=10000, resources=1000 | 2625 | 3208 | 7887 | 9750 | 10 | 31/31 | 0 | 3809523 |
| Ledger replacement | claims=100000, resources=1, distribution=uniform_sparse | 24565334 | 25643916 | 27087145 | 27658333 | 100000 | 31/31 | 0 | 4070777 |
| Ledger safe query | claims=100000, resources=1 | 28384250 | 28773437 | 29455879 | 29717792 | 100000 | 31/31 | 0 | 3523080 |
| Ledger replacement | claims=100000, resources=100, distribution=uniform_sparse | 10451583 | 10750416 | 11506183 | 11772083 | 100000 | 31/31 | 0 | 9567928 |
| Ledger safe query | claims=100000, resources=100 | 235625 | 267708 | 292984 | 301459 | 1000 | 31/31 | 0 | 4244031 |
| Ledger replacement | claims=100000, resources=1000, distribution=uniform_sparse | 9981792 | 10208458 | 10222016 | 10227792 | 100000 | 31/31 | 0 | 10018241 |
| Ledger safe query | claims=100000, resources=1000 | 22542 | 25812 | 37366 | 41917 | 100 | 31/31 | 0 | 4436163 |
| Overlapping-owner replacement | claims=1000, resources=1, distribution=fully_overlapping_same_owner, capacity=2 | 72875 | 89396 | 108503 | 114791 | 1000 | 31/31 | 0 | 13722126 |
| Overlapping-owner query | claims=1000, resources=1, distribution=fully_overlapping_same_owner, capacity=2 | 14417 | 23479 | 28529 | 29792 | 1000 | 31/31 | 0 | 69362558 |
| Overlapping-owner replacement | claims=10000, resources=1, distribution=fully_overlapping_same_owner, capacity=2 | 1175375 | 1240708 | 1288895 | 1299583 | 10000 | 31/31 | 0 | 8507923 |
| Overlapping-owner query | claims=10000, resources=1, distribution=fully_overlapping_same_owner, capacity=2 | 247709 | 308875 | 348024 | 364125 | 10000 | 31/31 | 0 | 40369950 |
| Overlapping-owner replacement | claims=100000, resources=1, distribution=fully_overlapping_same_owner, capacity=2 | 13104042 | 14104604 | 14180808 | 14211334 | 100000 | 31/31 | 0 | 7631233 |
| Overlapping-owner query | claims=100000, resources=1, distribution=fully_overlapping_same_owner, capacity=2 | 3131000 | 3258958 | 3865008 | 4119708 | 100000 | 31/31 | 0 | 31938677 |
| Sparse time | gap=1000, claims=1 | 250 | 458 | 1578 | 2041 | 2 | 31/31 | 0 | 8000000 |
| Sparse time | gap=1000000000000, claims=1 | 250 | 250 | 366 | 417 | 2 | 31/31 | 0 | 8000000 |
| Sparse time | gap=18446744073709551613, claims=1 | 250 | 271 | 292 | 292 | 2 | 31/31 | 0 | 8000000 |
| Single-agent line | nodes=101, edges=100, claims=0 | 143958 | 181937 | 232433 | 249584 | 702 | 31/31 | 0 | 4876422 |
| Reserved grid | side=16, nodes=256, directed_edges=960, blocked_edges=480, block_until=10 | 690333 | 789396 | 816400 | 822000 | 5780 | 31/31 | 0 | 8372770 |
| Warehouse batch end-to-end | owners=20, layout=independent_vertical_lanes | 598292 | 721708 | 748367 | 752042 | 180 | 31/31 | 0 | 300856 |
| Warehouse batch end-to-end | owners=100, layout=independent_vertical_lanes | 12807750 | 13522709 | 13727754 | 13769667 | 900 | 31/31 | 0 | 70269 |
| Warehouse batch end-to-end | owners=500, layout=independent_vertical_lanes | 308224250 | 316705604 | 320614895 | 321908583 | 4500 | 31/31 | 0 | 14599 |
| Warehouse batch end-to-end | owners=1000, layout=independent_vertical_lanes | 1287337500 | 1328899041 | 1349045837 | 1357111375 | 9000 | 31/31 | 0 | 6991 |
| Execution authority end-to-end | owners=1, delayed_ticks=1 | 8958 | 13416 | 27216 | 32667 | 2 | 31/31 | 0 | 223264 |
| Adversarial parallel edges | edges=100, successor_budget=10000 | 30458 | 35354 | 36891 | 37542 | 504 | 31/31 | 0 | 16547376 |
| Adversarial budget exhaustion | edges=100, successor_budget=0 | 2542 | 2708 | 2953 | 3041 | 6 | 0/31 | 31 | 2360346 |

Ledger replacement measures cloning the prepared ledger plus a one-claim
transaction. The uniform sparse cases use distinct owners. The overlapping
owner cases store fully overlapping claims from one owner against capacity two,
then measure a same-owner addition and a safe query. Safe query excludes
catalog and ledger setup. Batch timing includes model construction, proposal,
and commit. Execution-authority timing includes model construction,
registration, planning, commit, authorization, and arrival. Planner rows time
planning against prebuilt snapshots. The budget-exhaustion case deliberately
exercises rejection on every sample.

The sparse-time cases show similar query latency across gaps spanning almost
the full `u64` domain, consistent with work depending on claim boundaries
rather than enumerating ticks. The expanded batch run reaches 1,000 owners;
its end-to-end p50 is about 1.29 seconds on this machine. Batch timing does not
isolate construction, planning, or commit, so it does not identify which phase
dominates. Allocation and memory costs remain unmeasured.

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
