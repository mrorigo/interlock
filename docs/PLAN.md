# Interlock implementation plan

**Status:** Proposed execution plan  
**Source of truth:** [`SPEC.md`](SPEC.md)  
**Target:** Interlock v0.1.0  
**Planning baseline:** 2026-12-25

## 1. Purpose and current state

This plan turns the normative requirements in `docs/SPEC.md` into an ordered, reviewable implementation sequence. The specification remains authoritative for behavior, API semantics, limits, and conformance vectors. If implementation reveals a material ambiguity, record it in `docs/decisions.md`; do not weaken a requirement silently.

The repository currently contains a single Cargo package named `interlock` and a placeholder `src/main.rs`. The target structure is a Cargo workspace with a `no_std + alloc` library crate and a separate `std` CLI crate. Preserve useful repository work while transitioning to that structure. The specification and existing untracked repository files are inputs to this work; do not overwrite or discard them as part of scaffolding.

## 2. Delivery rules

1. Implement stages in order. A later stage may not bypass an unmet earlier exit gate.
2. Keep the correctness reference model independent from optimized algorithms. Tests must compare them rather than wrapping the same implementation twice.
3. Keep all authoritative mutations transactional. On any rejected operation, state, revision, IDs, registries, counters, and live locks remain unchanged as applicable.
4. Preserve deterministic behavior: canonical IDs and iteration, integer time, total tie-breaking, explicit work budgets, and versioned decision records.
5. Add executable conformance coverage as each behavior lands. Do not mark a vector complete based only on a demonstration or manual inspection.
6. Report implemented behavior, test results, benchmark measurements, limitations, and deviations separately. A target is not a measurement.
7. Keep production crates `#![forbid(unsafe_code)]`. The library must compile without default features using `no_std + alloc`; avoid hidden runtime, clock, random, I/O, thread, and logging dependencies in core algorithms.

## 3. Dependency order

```text
Stage 0: workspace and decisions
    ↓
Stage 1: time, resources, ledger, reference checks, transaction API
    ↓
Stage 2: graph, safe intervals, SIPP, independent verifier and oracle
    ↓
Stage 3: managed coordinator and plan lifecycle
    ↓
Stage 4: private batch overlay and prioritized multi-agent planning
    ↓
Stage 5: execution gate and combined authority
    ↓
Stage 6: hardening, reproducible benchmarks, documentation and publication
```

Stages 1–5 depend on all preceding exit gates. Stage 6 closes acceptance gaps across the entire product; it is not a substitute for missing stage functionality.

## 4. Stage 0 — scaffold and implementation decisions

### Scope

- Convert the current package into the specified Cargo workspace while preserving the package identity where practical.
- Create the library and CLI crate boundaries, required module boundaries, examples, fixture directories, documentation placeholders, and CI workflow.
- Establish edition 2024, proposed MSRV 1.85, `std` default feature, optional `serde`, `no_std + alloc` configuration, and `forbid(unsafe_code)` in production crates.
- Define shared scalar types, typed error conventions, configured input limits, and decision-record algorithm version 1 before higher-level APIs depend on them.
- Record justified implementation choices and unresolved specification questions in `docs/decisions.md`.
- Keep `docs/SPEC.md` unchanged as the normative baseline.

### Work products

- Root workspace `Cargo.toml` and crate manifests.
- `crates/interlock` module skeleton for `time`, `resource`, `ledger`, `graph`, `planner`, `multi`, and `diagnostics`; `execution` is introduced in Stage 5.
- `crates/interlock-cli` binary skeleton with no core logic duplicated in the CLI.
- CI jobs for formatting, linting, workspace tests, `no_std`, serde build, and documentation; extend for MSRV/WASM/extended tests when supported.
- `README.md`, `docs/decisions.md`, and fixture conventions.

### Exit gate

- Workspace builds with the declared toolchain and crate boundaries.
- Library builds with default features and with `--no-default-features`; serde-enabled no-default build is wired for the applicable target.
- Production crates forbid unsafe code.
- CI commands and fixture/version conventions are recorded and runnable or their unavailable environment requirements are stated.
- No dependency on Swarm, robotics types, geometry, simulator, network, database, or runtime has entered the core.

## 5. Stage 1 — reservation kernel

### Scope

Implement the general resource ledger without graph or planner dependencies.

1. Add checked logical time types, half-open intervals, `Forever`, overlap and containment operations, and overflow errors.
2. Add ordered strongly typed IDs, resource catalog, demand sets, claims, provenance, revisions, and domain validation.
3. Implement immutable snapshots and canonical claim queries by ID, resource, and owner.
4. Implement a deliberately simple boundary-enumeration validator as the reference oracle.
5. Implement the grouped-event sweep for production validation, including max-per-owner aggregation and grouped end/start boundaries.
6. Implement canonical conflict witnesses and deterministic transaction validation/error precedence.
7. Implement atomic commit, exact removals, deterministic claim ID allocation, revisioning, and failure rollback.
8. Implement load/contribution, safe interval, earliest feasible start, and prospective transaction conflict queries.
9. Add internal resource-to-claim and owner-to-claim indices where they preserve snapshot isolation and canonical ordering.

### Required verification

- Encode L01–L08 as executable tests.
- Add randomized differential checks between sweep and reference implementations for load, conflict, and safe interval behavior at event boundaries.
- Check transaction atomicity by comparing complete canonical state and subsequent ID allocation after every rejection path.
- Check input permutation invariance, exact duplicate claim allocation, sparse time gaps, `u64::MAX`, Forever, owner maximum semantics, and arithmetic exhaustion.
- Measure sparse-time behavior against widely separated ticks; the numeric horizon must not cause tick-by-tick work.
- Compile the library in `no_std + alloc` mode.

### Exit gate

- Every ledger conformance vector passes, including canonical conflict selection and no-mutation-on-error cases.
- Differential tests show agreement between the optimized sweep and independent reference algorithm.
- Snapshot isolation holds across later commits.
- No production query iterates through unused tick ranges.
- The no-default-features library build succeeds, and the ledger is usable without graph or execution modules.

## 6. Stage 2 — graph, SIPP, and independent plan verification

### Scope

1. Implement immutable, validated directed graphs with domain/version checks, unique IDs, canonical adjacency, positive edge durations, and request access filters.
2. Expand each edge's effective demand using max-union of transit, source hold, and destination hold demands.
3. Add request-scoped, immutable-view safe interval caches for node and effective-edge demands. Count distinct boundaries and cached work according to the spec.
4. Implement deterministic SIPP with the specified state labels, queue ordering, successor interval arithmetic, horizon rules, checked insertion sequence, and three explicit budgets.
5. Reconstruct moves and compile canonical phase claims, retaining adjacent equal claims as required for stable ID ordering.
6. Implement a plan verifier independent of search internals. Reconstruct routes from edge IDs, validate request/access/version/token/dwell/timing/goal, compile claims independently, and check full candidate-ledger capacity.
7. Implement an independent small-horizon time-expanded oracle for test comparison.
8. Add single-plan CLI scenario parsing/output only after the DTO contract is documented and validated.

### Required verification

- Encode P01–P13 as executable tests, including tied parallel edges, horizon inclusivity, terminal Forever holds, boundary departures, sparse trillion-tick gaps, and exact budget accounting.
- Differentially compare SIPP existence and earliest arrival with the independent oracle over generated small graphs and reservation sets. Keep seeds and minimized regressions in version control.
- Mutate valid plans and submit forged route, timing, ownership, graph, request, token, resource, and claim data; verifier/commit must reject each applicable mutation.
- Verify deterministic output under node, edge, claim, and fixture input permutations.
- Check all error paths leave the ledger unchanged.

### Exit gate

- P01–P13 pass and SIPP matches the oracle for the configured differential corpus.
- The earliest-arrival objective holds for tested cases; finite goal visits are not incorrectly treated as terminal.
- Work counters match exact-limit tests and budget exhaustion is distinct from no plan.
- Every accepted plan passes independent verification; no caller-supplied claim list can stand in for route verification.
- No production planner loop advances one tick at a time.

## 7. Stage 3 — managed coordinator

### Scope

1. Encapsulate ledger, graph, managed-plan registry, stationary-hold registry, and lifecycle state behind a coordinator facade.
2. Track exact managed claim IDs, plan IDs, plan/request data, and revisions. Keep plan and grant namespaces separate and deterministic.
3. Register stationary owners only with explicit trusted stationary evidence and atomically acquire indefinite node-hold claims.
4. Support immutable coordinator snapshots and pure proposal planning against snapshots or validated private overlays.
5. Implement stationary-only replacement: remove all old managed claims for the owner, verify a newly proposed plan against the resulting candidate ledger, then publish registry and ledger changes together.
6. Implement explicit retirement and conversion to stationary hold using trusted evidence; do not infer clearance from time or horizon.
7. Add a restricted external-claim/block API that cannot forge or remove managed provenance.
8. Document current/future ledger commitments versus external historical audit records.

### Required verification

- Encode M01 and M07, plus stale replacement and forged managed-claim cases, as executable tests.
- Assert registration, replacement, retirement, and external claim operations are atomic across ledger and registry.
- Verify failed replacement preserves prior plan, claim IDs, plan-ID counter, revision, and hold registration.
- Verify a managed plan replacement checks all other owners and external blocks against the resulting full candidate state.
- Verify owner uniqueness and exact stationary evidence requirements.

### Exit gate

- No public API exposes mutable access that bypasses managed-claim ownership rules.
- All managed mutations update ledger and registry atomically with one revision increment per successful reservation mutation.
- Stale, invalid, conflicting, or exhausted operations preserve all prior managed and ledger state.
- Evidence is documented and represented as a trusted assertion, not a sensor certificate.

## 8. Stage 4 — prioritized multi-agent coordination

### Scope

1. Validate unique registered participants, request IDs, common planning tick, priorities, and stationary evidence.
2. Build a private draft from the base snapshot. Remove participant managed claims and atomically install indefinite temporary holds for all participants.
3. Plan sequentially in canonical priority order (priority descending, owner ascending, request ascending); remove only the current participant's temporary hold, run SIPP, and add its full plan to the draft.
4. Add aggregate batch work accounting across queue pops, successor examinations, and boundary examinations. A request receives the componentwise minimum of remaining batch and request budgets.
5. Return precise per-request failure, first conflict witness, attempted order, work totals, and distinction between no solution for attempted order and exhausted budget.
6. Add explicit caller-supplied alternate priority permutations, defaulting to the baseline order, with shared budgets and sequential evaluation from the same base snapshot.
7. Produce a provisional batch proposal; on commit, revalidate evidence, routes, plans, registry changes, and final combined ledger state before a single atomic publication.
8. Add batch/replay CLI operations and deterministic warehouse scenario generation after the batch DTO and replay formats are specified.

### Required verification

- Encode M02–M06 as executable tests, including the first failed and second successful order, initial occupancy conflict, order-dependent incompleteness, stale commit, and shared budget exhaustion.
- Verify all-or-nothing behavior and that proposal trials consume no authoritative plan/claim IDs or revisions.
- Verify every successful batch satisfies the full ledger invariant, including retained nonparticipant commitments and external blocks.
- Permute input request order and explicit order lists where semantics allow; ensure deterministic records and outcomes.
- Verify diagnostics describe attempted order/failure accurately and never assert general MAPF infeasibility.

### Exit gate

- Batch proposals are private and non-authoritative until the one atomic commit.
- Baseline and explicit alternate order behavior is deterministic and bounded by shared work counters.
- Failure and budget outcomes are distinct, and no partial prefix is committed.
- M02–M06 and state-preservation checks pass.

## 9. Stage 5 — execution authorization gate

### Scope

1. Add a separate live lock ledger indexed by resource and owner with no expiry; enforce capacity using max-per-owner loads.
2. Implement stationary, in-transit, quarantined, and retired/tombstoned owner states, plus checked monotonic observed ticks and a gate revision.
3. Implement atomic live registration and scheduled step authorization. Authorization must match current plan/step and exact planned departure time, replacing the owner's stationary lock with full effective-edge locks.
4. Implement arrival confirmation using exact grant/plan/owner/edge/step evidence and explicit clearance assertions. Atomically replace transit locks with destination hold.
5. Keep locks indefinitely after lateness, command ambiguity, health loss, or missing evidence. Implement quarantine retaining all held resources.
6. Implement explicit stationary/out-of-domain recovery with conflict validation, old grant/plan fencing, and atomic coordinator/gate coupling.
7. Expose a combined authority that does not provide mutable bypass access to either coordinator or gate; stage and validate cross-authority changes before publishing either.
8. Add live conflict diagnostics and deterministic cyclic SCC wait-for diagnostics, labeled as candidates rather than proof of deadlock.
9. Add an in-memory delayed-agent example and document process-loss/restart reconciliation requirements.

### Required verification

- Encode E01–E06 as executable tests, including delayed occupation beyond planned end, early/late arrival, replayed and stale evidence, wrong grant/plan fields, quarantine/recovery, and deterministic SCC output.
- Add sequence/state-machine tests. Independently recompute live load after every accepted transition and compare full state, counters, and both authorities after rejected transitions.
- Verify no clock-only transition releases a lock; no failure path consumes a grant ID or gate revision.
- Verify active transit and quarantine block ordinary plan replacement/retirement and old plan/grant identities are fenced after authorized replacement/recovery.
- Verify gate revisions reject stale combined proposals and reject observed-tick regression.

### Exit gate

- E01–E06 and state-machine checks pass.
- Live locks never expire from time passage alone.
- Rejected operations preserve locks and both authority states; accepted cross-authority operations publish atomically.
- Old grants and plans cannot be replayed after completion, replacement, recovery, or retirement.
- Documentation clearly limits the gate to a process-local modeled kernel with trusted evidence; no physical safety, durable recovery, or distributed fencing claim is made.

## 10. Stage 6 — hardening and publication

### Scope

1. Close remaining mandatory acceptance checklist items and audit every normative requirement/vector against implementation and tests.
2. Complete CLI validation, error output, exit codes, byte limits, versioned DTO validation, unknown-field rejection, canonical decimal-string handling, and replay checks.
3. Complete user documentation: README quick start; `docs/model.md`; `docs/integration.md`; `docs/benchmarks.md`; examples for capacity scheduling, warehouse traffic, delayed execution, and replay.
4. Add extended property/differential suites, fuzz targets for DTOs/model/transactions/planner/replay, MSRV checks, release tests, and selected WASM/no_std validation where toolchains are available.
5. Run clean-checkout build and quality gates. Record commands, compiler/target/features, seeds, and results.
6. Benchmark ledger, sparse time, single-agent planning, batch, dynamic delayed execution, and adversarial workloads. Report p50/p95/p99/max, throughput, success and budget-exhaustion rates, operations, and memory/allocation data where measurable.
7. Verify package contents, dual-license files, dependency compatibility, public API docs, and release limitations.
8. Produce an implementation report with completed stages, deviations, unresolved risks, benchmark evidence, and supported target scope.

### Required quality gates

Run the commands specified in `SPEC.md` §16.3, plus documented MSRV, release-mode, selected WASM, and extended property-test checks when those environments are available. Do not suppress a failed gate by changing the documented target; explain any unavailable check and its consequence.

### Exit gate

- All mandatory stages are complete or each deviation is explicitly documented and accepted as a release limitation.
- Every normative vector is an executable test or an explicitly specified integration procedure.
- Independent ledger/SIPP/state-machine validation shows no invariant failures in the recorded corpus.
- All invalid, stale, and exhausted paths preserve authoritative state.
- Determinism is verified for repeated runs and input permutations; platform scope is disclosed.
- `no_std + alloc`, unsafe-code prohibition, package/license requirements, and CI scope are verified.
- Benchmark results are reproducible and clearly separated from proposed targets.
- User-facing docs explain max-per-owner accounting, endpoint-conservative edges, positive dwell, indefinite terminal holds, execution locks, trusted evidence, and the restart boundary.
- No mandatory path contains an empty placeholder or unimplemented function; no prohibited safety, real-time, physical collision, or global-optimality claims appear.

## 11. Cross-stage traceability checklist

| Requirement area | First implementation stage | Main acceptance evidence |
|---|---:|---|
| Integer time, IDs, domain, resource catalog | 0–1 | Unit tests; L01, L04, L07, L08 |
| Atomic ledger and max-per-owner capacity | 1 | Reference differential tests; L01–L08 |
| Safe intervals and sparse-time behavior | 1 | L05; sparse-time measurements; oracle checks |
| Graph demand expansion and positive dwell | 2 | P01–P10; independent plan verifier |
| Deterministic SIPP and explicit budgets | 2 | P08–P11; exact-limit tests; time-expanded oracle |
| Managed plan ownership and lifecycle | 3 | M01, M07; state-preservation checks |
| Prioritized batch and alternate orders | 4 | M02–M06; atomic commit and aggregate counters |
| Live locks and execution evidence | 5 | E01–E05; transition sequence tests |
| Deadlock candidate diagnostics | 4–5 | E06; deterministic SCC permutation test |
| DTO, CLI, replay, packaging | 0, 2, 4, 6 | Schema fixtures, CLI exit behavior, clean package check |
| no_std, CI, cross-target scope | 0–1, 6 | Build matrix and documented unavailable targets |
| Performance and publication evidence | 6 | Reproducible benchmark report with environment metadata |

## 12. Per-stage handoff record

At the end of each stage, report:

1. Files and public APIs added or changed.
2. Conformance vectors and other tests run, including commands and outcomes.
3. Exit-gate status, with any blocked item named directly.
4. Benchmark evidence available at that stage; state “not measured” when applicable.
5. Decisions or deviations added to `docs/decisions.md`.
6. Unresolved risks and the next stage that depends on their resolution.

Do not label the project complete until the Stage 6 exit gate is satisfied.
