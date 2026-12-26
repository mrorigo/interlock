# Implementation decisions

This log records choices needed to implement `SPEC.md`. Normative requirements
remain in that file. New decisions must include scope, reason, and any change to
observable behavior; decisions that change public semantics require review and
a specification/conformance update.

## D001 — workspace crate boundaries

- **Status:** Accepted for Stage 0
- **Decision:** Use one workspace with a production library package named
  `interlock` and a separate `interlock-cli` binary package. Move the current
  root package implementation into `crates/interlock`; the root manifest becomes
  a virtual workspace manifest.
- **Reason:** This matches the specified library/CLI separation while preserving
  the library package name.
- **Impact:** Consumers building the former root binary path must use the CLI
  workspace package. The existing binary is only a placeholder.

## D002 — initial configured limits

- **Status:** Accepted for Stage 0
- **Decision:** `ModelLimits::DEFAULT` uses the proposed finite counts in
  `SPEC.md` §13.3: resources 100,000; nodes 100,000; edges 500,000; claims
  1,000,000; demands per set 256; cached intervals per search 1,000,000; batch
  owners 1,000.
- **Reason:** These are explicit initial defaults from the specification.
- **Impact:** Counts are input limits, not performance or memory guarantees.

## D003 — optional serde foundation

- **Status:** Accepted for Stage 0
- **Decision:** Keep serde optional in the library, with allocation and derive
  support but without default features. Enable its `std` integration only when
  the library `std` feature is enabled. The CLI may use `serde_json` because it
  is a `std` application.
- **Reason:** Data exchange is optional for the core and required for the CLI
  scenario format described in the specification.
- **Impact:** DTOs and validation conversions are deferred until their
  implementation stages; enabling serde alone does not provide a wire format.

## D004 — correctness-first snapshot storage

- **Status:** Accepted for Stage 1
- **Decision:** Snapshots own cloned ordered claim maps and resource/owner
  indices. Commits build a complete candidate map and indices before publishing.
- **Reason:** This makes snapshot isolation and failure atomicity easy to audit
  before introducing shared persistent storage or incremental mutation.
- **Impact:** Snapshot and commit cost initially scales with total ledger size;
  optimize only after benchmarks while retaining differential validation.

## D005 — interval and conflict validation

- **Status:** Accepted for Stage 1
- **Decision:** Use `Forever` as a distinct interval endpoint. The optimized
  validator sweeps grouped boundaries while maintaining per-owner unit
  multisets; the test reference independently enumerates every boundary and
  recomputes owner maxima.
- **Reason:** This directly encodes half-open boundary semantics and max-per-owner
  aggregation while keeping an oracle structurally separate from the sweep.
- **Impact:** Safe interval queries scan relevant resource claims and merge
  adjacent feasible spans; they do not depend on numeric tick distance.

## Open implementation notes

- Stage 0 records the shared ID/time scalar wrappers, limit configuration, and
  decision version. Stage 1 adds checked time operations, resource validation,
  ledger state, and transactional capacity checks. Stage 2 adds graph planning,
  route verification, and schema version 1 single-plan exchange.

## D006 — standalone provenance for raw planner proposals

- **Status:** Accepted for Stage 2
- **Decision:** The Stage 2 verifier returns route-derived `NewClaim` values with
  `Standalone` provenance. Managed plan provenance and stable `PlanId` linkage
  are assigned by the Stage 3 coordinator when it commits a managed proposal.
- **Reason:** The raw planner is pure and must not allocate authority-owned IDs
  or imply that a proposal is already registered as a managed plan.
- **Impact:** Callers can verify and inspect exact claims before commit. A raw
  plan remains tied to its source token and graph version and cannot be treated
  as a managed plan without coordinator validation.

## D007 — request-local cache limit behavior

- **Status:** Accepted for Stage 2
- **Decision:** Exceeding `cached_intervals_per_search` is a typed model-limit
  error, while queue, successor, and safe-boundary work limits produce the
  `BudgetExhausted` outcome with completed counters.
- **Reason:** Cache size is a configured accepted-model limit; search budgets
  describe incomplete deterministic work. Keeping those outcomes distinct
  avoids presenting a model-size rejection as an incomplete search.
- **Impact:** A query that reaches the cache limit returns no plan and reports a
  model-limit error; callers can raise the graph's configured limit and retry.

## D008 — coordinator-owned managed holds and external blocks

- **Status:** Accepted for Stage 3
- **Decision:** The coordinator keeps its ledger private, assigns a distinct
  `ManagedHold` provenance to stationary holds, assigns `PlanId` provenance to
  route claims, and rewrites caller additions to `ExternalBlock`. External
  removal accepts only exact IDs currently marked as external blocks.
- **Reason:** Registry state and the ledger must publish together, and callers
  must not be able to remove or forge managed claim ownership through the
  coordinator API.
- **Impact:** A generic standalone `Ledger` remains independently available.
  The coordinator models only current and future commitments; callers retain
  receipts and observations externally when they need immutable audit history.

## D009 — additive temporal conflict model

- **Status:** Accepted for v0.2 implementation
- **Decision:** Preserve resource-only planning as the reference API and add a
  separate temporal model whose stationary and departure partitions are bound
  to domain, graph, profile, configuration, and model version. Only certified
  clear spans may authorize a phase. Missing, conservative, or undetermined
  spans remain blocked and are reflected in outcome quality. Hybrid authority
  mutations publish model entries and resource claims under one revision.
- **Reason:** The temporal model must be able to constrain routes without
  changing the meaning of existing resource claims or allowing incomplete
  model data to become clearance.
- **Impact:** Hybrid planning uses explicit model budgets and independent plan
  verification. Execution-time geometry authorization requires a live-model
  implementation and retains transit locks until accepted arrival or recovery
  evidence. The core does not verify the correctness of a model's certificates.

## D010 — published occupancy is visible to hybrid route queries

- **Status:** Accepted for v0.2 implementation
- **Decision:** Add view-aware stationary and departure query hooks that
  receive published model occupancies. Hybrid proposals and independent route
  verification pass entries owned by other participants and omit the
  requesting owner's replaceable managed entries. Existing model
  implementations retain source compatibility through defaults that call the
  original query methods. Complete candidate-view validation remains required
  before publication.
- **Reason:** Commit-time rejection preserves safety but cannot help a planner
  find another departure or route around an occupancy that already exists in
  the model authority.
- **Impact:** Dynamic occupancy-aware models should implement the view-aware
  hooks. Legacy models continue to work for static temporal partitions and
  rely on full-view validation to reject conflicts at commit.
