# Conflict model benchmark evidence

## Environment and method

Measurements were collected on macOS 27.0, arm64, using Rust 1.99.1 and the
optimized Cargo bench profile. The host did not expose a CPU model through the
available `sysctl` query. These are one-run measurements with 31 samples per
hybrid case. Each sample times one `hybrid_plan` call over a prebuilt graph,
snapshot, request, and scripted model. Allocation counts and memory use were
not measured. There is no paired before/after comparison in this report.

The hybrid benchmark command is:

```text
cargo bench -p interlock --bench hybrid_planning
```

## Scripted hybrid SIPP

| Departure spans | Unknown stride | p50 ns | p95 ns | p99 ns | max ns | Operations | Found | Unknown quality |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 2 | none | 2,000 | 11,750 | 124,833 | 124,833 | 8 | 31/31 | 0/31 |
| 32 | none | 2,542 | 7,625 | 8,500 | 8,500 | 8 | 31/31 | 0/31 |
| 512 | none | 9,959 | 20,083 | 41,209 | 41,209 | 8 | 31/31 | 0/31 |
| 2,048 | none | 26,250 | 35,375 | 57,417 | 57,417 | 8 | 31/31 | 0/31 |
| 2,048 | 100 | 25,083 | 29,000 | 53,500 | 53,500 | 8 | 31/31 | 31/31 |
| 2,048 | 2 | 26,417 | 44,458 | 48,333 | 48,333 | 8 | 31/31 | 31/31 |

Unknown stride inserts an undetermined span every N spans. Any such span
lowers result quality to a route earliest within certified windows. The route
and logical operation count stay the same in these cases. Nanosecond timings
are sensitive to host scheduling; with 31 samples, p99 is the largest sample
under the index-based percentile calculation used by the benchmark.

| Workload | Entries | p50 ns | p95 ns | p99 ns | max ns | Operations | Successes |
|---|---:|---:|---:|---:|---:|---:|---:|
| Hybrid external batch commit | 10 | 625 | 4,333 | 7,625 | 7,625 | 10 | 31/31 |
| Hybrid external batch commit | 100 | 3,542 | 8,791 | 60,042 | 60,042 | 100 | 31/31 |
| Hybrid external batch commit | 1,000 | 43,542 | 79,750 | 84,542 | 84,542 | 1,000 | 31/31 |
| Hybrid external batch commit | 10,000 | 647,500 | 838,834 | 875,459 | 875,459 | 10,000 | 31/31 |
| Hybrid live gate validation | one transit grant | 2,292 | 5,167 | 6,583 | 6,583 | 1 | 31/31 |

## Resource-only workloads

The full baseline workload command completed:

```text
cargo bench -p interlock --bench workloads
```

| Workload | Parameters | p50 ns | p95 ns | p99 ns | max ns | Operations | Successes | Budget exhausted |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| Warehouse batch | 500 owners | 309,200,459 | 313,779,541 | 316,956,845 | 318,076,083 | 4,500 | 31/31 | 0/31 |
| Warehouse batch | 1,000 owners | 1,275,398,042 | 1,291,950,917 | 1,295,070,858 | 1,296,205,458 | 9,000 | 31/31 | 0/31 |
| Execution authority | one owner, one delayed tick | 9,042 | 15,229 | 33,487 | 40,375 | 2 | 31/31 | 0/31 |
| Adversarial parallel edges | 100 edges | 30,875 | 39,041 | 48,591 | 50,667 | 504 | 31/31 | 0/31 |
| Adversarial budget exhaustion | 100 edges, successor budget 0 | 3,458 | 3,625 | 3,929 | 4,042 | 6 | 0/31 | 31/31 |

## Resource-only sparse-time baseline

The separate baseline command is:

```text
cargo bench -p interlock --bench sparse_time
```

| Gap ticks | Queries | Total ns | ns/query |
|---:|---:|---:|---:|
| 1,000 | 10,000 | 4,481,083 | 448 |
| 1,000,000,000,000 | 10,000 | 3,776,583 | 377 |
| 18,446,744,073,709,551,613 | 10,000 | 3,584,667 | 358 |

The sparse-time rows came from a separate run. These benchmark programs are
not directly comparable as a regression ratio. The workload executable
includes other ledger, planning, grid, and batch cases; selected
coordination-heavy rows are shown above.

## Remaining benchmark work

The hybrid batch benchmark measures external model occupancy batch commits,
while hybrid live-gate validation measures authorization of one transit grant
against a precommitted plan. Managed multi-owner hybrid batch commits and
allocation/memory measurements remain unmeasured. These results are evidence
for the current implementation, not performance targets or a release
recommendation.
