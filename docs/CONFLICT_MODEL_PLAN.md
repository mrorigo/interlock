# Extensible conflict model implementation plan

**Status:** Approved execution plan
**Change request:** [`CR-CONFLICT-MODEL.md`](CR-CONFLICT-MODEL.md) (IL-CR-001)
**Baseline contract:** [`SPEC.md`](SPEC.md)
**Target:** Interlock v0.2.0
**Footprint bridge:** Deferred to v0.3

## 1. Purpose and scope

This plan delivers the approved temporal conflict model abstraction without
changing the resource-only contract. Interlock v0.2.0 adds model-certified
stationary windows and edge-departure windows, a hybrid planner, combined
authority and batches, and a separate capability for models that can provide
retained live locks.

The v0.2 implementation uses a deterministic scripted test model. It adds no
geometry dependency and makes no physical-safety claim. The Footprint adapter,
continuous geometry implementation, and its F01–F08 bridge fixtures remain
v0.3 work.

## 2. Delivery rules

1. Keep the existing resource ledger, resource-only planner, Coordinator API,
   schema-v1 records, decision version, and golden results intact. Add a
   separate hybrid facade; do not make resource-only callers supply a model or
   model budget.
2. Keep resource and extension constraints conjunctive. An extension cannot
   lower capacity, relax a resource block, or replace a baseline conflict.
3. Use a single hybrid revision and staged publication for resource, model,
   registry, and live-lock state. Rejected operations preserve all observable
   state and counters, including IDs.
4. Treat only `Certified` as approval. Preserve `Conflict`,
   `ConservativeBlock`, `Undetermined`, budget exhaustion, and model errors as
   distinct outcomes through planning, commit, replay, and diagnostics.
5. Keep model data immutable for each snapshot and bind it to the exact domain,
   graph, profile, configuration, and model version. Never trust a caller's
   cached view or certificate at commit.
6. Require deterministic operation counters and explicit budgets. No hidden
   timeout, wall clock, random tie-breaking, or unlimited commit validation.
7. Keep Interlock free of geometry and robotics dependencies. Production Rust
   remains safe, and the core continues to build as `no_std + alloc`.
8. Land tests with each phase. Record decisions and deviations before changing
   a normative rule; do not defer atomicity and rollback tests to the release
   phase.

## 3. Dependency order

```mermaid
flowchart TD
    P0[ P0 Baseline compatibility ] --> P1[ P1 Model contract and hybrid SIPP ]
    P1 --> P2[ P2 Atomic hybrid authority and batches ]
    P2 --> P3[ P3 Hybrid live-lock capability ]
    P3 --> P4[ P4 Hardening and v0.2 release ]
    P4 -. separate follow-on .-> P5[ P5 Footprint bridge for v0.3 ]
```

P5 is not a v0.2 exit criterion. It must remain a separate crate or repository
integration and must not add a mandatory dependency to Interlock.

## 4. Phase plan

### P0 — Freeze and verify the baseline

**Purpose:** Establish exact v0.1 behavior before adding another constraint
family.

**Work products:**

- Record the baseline commit, public resource-only API, package versions,
  decision version, schema-v1 fixtures, and current benchmark command/results.
- Run the existing full, release, no-default-features, serde, MSRV, WASM,
  package, and CLI replay checks from a clean checkout.
- Add semantic API/output snapshots only where current golden fixtures do not
  already protect behavior. Do not duplicate the whole test suite through an
  identity adapter yet.
- Record resource conflict precedence, interval endpoints, max-per-owner load,
  batch order, stale proposal behavior, and live-lock lifecycle as baseline
  compatibility assertions.

**Exit gate:** The existing resource-only suite passes unchanged; baseline
outputs and decision version are recorded; a clean v0.2 branch/worktree can be
reproduced. No hybrid code is allowed to change direct resource-only behavior.

### P1 — Model contract, partitions, and pure hybrid planner

**Purpose:** Implement the extension boundary and prove planner semantics
without an external geometry implementation.

**Work products:**

- Add model/profile identity and version types bound to domain, graph version,
  immutable profile/configuration, and model implementation version. Define
  exact equality or authority-managed generation binding; a caller hash alone
  is not proof of identity.
- Add canonical `Phase` and `ModelEntry` representations for node holds, edge
  motion, terminal holds, and validated external occupancies. Use deterministic
  provisional identities for draft entries.
- Define model validation results and stable error categories for certified,
  conflict, conservative block, undetermined, budget exhaustion, malformed
  model, and internal errors.
- Add structural validators for stationary and departure partitions: exact
  query bounds, ordered nonempty spans, no gaps/overlaps, compatible-span
  merging, and `Forever` only on a final stationary span.
- Add deterministic model-budget counters for view construction, stationary
  queries, departure queries, and validation. Bound model input and cache
  storage separately from work counters.
- Add a `TemporalConstraintModel` abstraction and an identity model. Keep the
  original resource-only APIs and planner path intact.
- Add a scripted temporal model with exact, predeclared node-safe partitions
  and shifted edge restrictions. Its oracle must be independent of hybrid SIPP
  window calculations.
- Add pure hybrid graph/planner entry points. Convert each baseline resource
  edge-safe interval to valid integer departure instants, intersect with
  `CertifiedClear` model departure spans, and search only certified node and
  departure windows.
- Preserve uncertainty in outcome quality. Distinguish exact-model earliest
  results, earliest in certified windows, no certified plan, exact no-plan,
  and budget exhaustion. A found route still requires independent full
  verification.
- Add an explicit hybrid graph builder for geometry-only routes if the model
  certifies nonempty additional occupancy while resource demands are empty.
  Existing Graph constructors continue to reject empty node/effective-edge
  demands.

**Conformance coverage:** A01–A05, A08, A12. Include at least 10,000 seeded
small-model differential cases against independent time-expanded enumeration.

**Exit gate:** Partitions are structurally checked; no unknown or conservative
span is treated as clear; checked arithmetic covers departure and endpoint
boundaries; exact scripted cases match the independent oracle; and the
resource-only planner's observable results remain unchanged.

### P2 — Atomic hybrid authority, managed lifecycle, and batches

**Purpose:** Make planned additional occupancies authoritative and transaction
safe.

**Work products:**

- Add `HybridCoordinator<M>` and immutable `HybridSnapshot<M>` around the
  existing resource and managed-plan authority. Bind proposals to one domain
  and one shared revision plus exact graph/model/profile identities.
- Keep immutable model entries and views in snapshots. Prevent mutable access
  to the underlying ledger or extension authority through the hybrid facade.
- Implement one staged commit path: validate revision and evidence; reconstruct
  canonical phases; stage resource and model replacements; validate resource
  capacity first; build and validate the complete candidate model view; stage
  all IDs/counters; publish once.
- Support successful geometry-only changes with one revision increment even
  when no resource claims change. Preserve rejection of empty direct ledger
  transactions; do not synthesize dummy claims to bump a revision.
- Preserve exact managed provenance fencing. Replacement removes only the
  affected owner's managed resource and model entries; external occupancy is
  retained unless the explicit operation targets it.
- Add validated external additional occupancy insertion/removal, provenance,
  owner identity rules, and lifecycle. Registered managed owners cannot be
  reused for unrelated external occupancy.
- Add complete-set verification at commit. A planner cache or model-supplied
  view is advisory and never the committed certificate.
- Implement private hybrid batch drafts with all participating owners'
  indefinite initial holds, canonical priority order, alternate order
  attempts, aggregate model/resource budgets, and one atomic final commit.
- Preserve baseline resource error precedence and deterministic model witness
  ordering. Hybrid diagnostics must not invent resource IDs for model
  conflicts.

**Conformance coverage:** A02, A06, A07, A09, A11, plus existing M/E vectors.
Add injected model-build/validate failures and compare the entire state,
revision, registries, resource IDs, model entry IDs, and counters after every
rejection path.

**Exit gate:** Stale, malformed, conflict, unknown, and exhausted operations
publish no partial state; geometry-only accepted mutations stale prior
snapshots; later batch requests see earlier complete plans and unplanned holds;
baseline resource behavior and precedence are unchanged.

### P3 — Hybrid execution capability and retained live locks

**Purpose:** Allow only models with sound live-lock support to participate in
execution authorization.

**Work products:**

- Add a separate `LiveConstraintModel` capability with stationary-lock,
  transit-lock, and complete live-view validation operations. A scheduling-only
  model can use pure planning but cannot instantiate a gated hybrid authority.
- Add `HybridExecutionCoordinator<M>` as the sole authority for combined
  planned, resource-live, and model-live state. It stages both lock families
  and the managed plan under one publish operation.
- Reserve stationary locks at registration and complete movement locks on
  authorization. Bind grants to exact plan/edge/profile/model identity.
- Keep live compatibility independent of nominal time. Locks do not expire;
  only exact trusted arrival/clearance or explicit recovery changes them.
- On conflict, unknown, model error, or exhausted validation budget, do not
  consume IDs or change either authority. Preserve quarantine, stale-grant,
  early/late arrival, and recovery fencing semantics.
- Keep live model budgets separate from planning/commit budgets and make them
  explicit at each mutation.

**Conformance coverage:** A10 and A11, plus every existing E01–E06 lifecycle
case through the original resource-only authority. Mock live-model conflicts,
unknowns, and fault injection must cover both resource and additional-model
failure independently.

**Exit gate:** No scheduled timestamp releases a live model lock; every
combined operation publishes both lock families atomically; invalid/stale
evidence preserves both authorities; gate capability is enforced by the type
or constructor boundary.

### P4 — Hardening and v0.2.0 release

**Purpose:** Finish the compatibility, evidence, packaging, and migration work
for the approved abstraction.

**Work products:**

- Update the normative specification with an additive v0.2 hybrid section.
  Keep v0.1 resource-only rules intact and document supported model
  assumptions, completeness, conservative/unknown outcomes, identity,
  budgets, and live-lock capability.
- Add a migration guide and API/wire examples. Keep schema v1 and resource-only
  decision records stable; add a separate tagged hybrid schema v2 and reject
  unknown versions without resource-only fallback.
- Add deterministic serde DTOs and validated conversion for model/profile
  identity, hybrid state, proposals, outcomes, diagnostics, and replay. Do not
  serialize pointer identity or opaque scene handles.
- Extend CLI validation/replay for hybrid schema v2. Keep version-1 fixture
  behavior unchanged and reject unknown fields/versions.
- Expand CI with full/no_std/serde, release, MSRV, selected WASM, scripted
  differential, fuzz-target compile/run smoke, and package checks.
- Fuzz partition validation, model DTOs, transactions, planner inputs, and
  replay. Preserve minimized failures as regression fixtures. Run sustained
  campaigns where practical and record durations/corpus/results.
- Benchmark baseline resource-only regressions separately from scripted hybrid
  SIPP, departure-window scale, large batches, unknown rates, and live-gate
  validation. Report p50/p95/p99/max, operation counts, success/unknown rates,
  and allocation/memory data where measurable. Keep one-run measurements
  separate from proposed targets.
- Verify both crate archives, dual-license files, dependency graph, public API
  docs, and version alignment. Bump workspace/crate versions to `0.2.0` only
  after all phase gates pass. Publish nothing as part of implementation unless
  separately requested.

**Exit gate:** All A01–A12 are executable and pass; baseline gates pass;
independent exact-model differential coverage is at least 10,000 deterministic
cases; docs and replay describe the actual behavior; package/MSRV/no_std/WASM
results and release limitations are recorded; no mandatory Footprint or other
geometry dependency is present.

### P5 — Footprint bridge, separate v0.3 work

This is a follow-on, not part of v0.2.0. Start only after Footprint conforms to
its own specification. Build a separate adapter crate, bind immutable profiles
and scene identity, implement certified continuous stationary/departure spans
and untimed live envelopes, then execute F01–F08. Do not bring Footprint into
the Interlock core or use the bridge to control physical agents.

## 5. Conformance and test matrix

| Area | Required evidence | Phase |
|---|---|---:|
| Baseline compatibility | Existing L/P/M/E suite, schema-v1 goldens, resource-only output and decision version | P0–P4 |
| Partition contract | Gaps, overlaps, wrong bounds, invalid `Forever`, adjacent merge, unknown tails | P1 |
| Departure arithmetic | Resource `[5,10)` with duration 3 gives integer starts 5, 6, 7; checked horizon/overflow cases | P1 |
| Scripted planner | A03–A05 and A12 independent oracle, including start/goal dwell and ties | P1 |
| Model identity | Cross-domain, graph/profile/config/version mismatch; missing template never defaults clear | P1–P2 |
| Atomic authority | A06–A08/A11, geometry-only revision, full rollback including IDs/counters | P2 |
| Hybrid batch | A09, alternate order budget aggregation, temporary holds, no partial publish | P2 |
| Live locks | A10/A11, no expiry, exact evidence, both lock families atomic | P3 |
| Wire/replay | schema v1 unchanged; tagged v2; unknown fields/version rejected; deterministic replay | P4 |
| Release gates | format, Clippy, tests, no_std+serde, release, MSRV, WASM, fuzz, package, benchmark | P4 |

## 6. API and compatibility decisions

- Keep `Coordinator`, `Snapshot`, `Ledger`, and `plan` resource-only behavior
  as the reference surface. Add `HybridCoordinator<M>`,
  `HybridSnapshot<M>`, a hybrid planner, and `HybridExecutionCoordinator<M>`.
- Prefer static model generics over dynamic plugin registration. Model trait
  and wire changes must not expose mutable authority or model-index handles.
- Preserve resource conflict precedence and existing resource diagnostic
  shapes. Add a typed hybrid diagnostic union.
- Preserve baseline resource decision version and schema v1. Hybrid records
  carry their own tagged schema/model decision version and validated payload.
- Use one shared authoritative revision. Do not fake resource changes to
  represent model-only mutations.
- Preserve half-open resource claims. Document any different continuous
  additional-model boundary semantics and require the model to enforce them.
- Keep baseline nonempty demands for original graph constructors. Geometry-only
  routes require a separate explicit hybrid constructor.

## 7. Risks and controls

1. **Unsound model certificates.** Make model code/version/profile identity
   part of the trusted computing base; structurally validate partitions and
   independently validate complete candidate state. Do not claim the core
   proves geometry implementations correct.
2. **Incomplete departure partitions.** Propagate unknown/conservative status
   into outcome quality. Never convert unresolved ranges to clear or exact
   no-plan.
3. **Stale caches or identity aliasing.** Bind caches to exact immutable view,
   profile, query bounds, budget policy, and draft generation; do not trust
   arbitrary hashes as identity.
4. **Cross-authority partial commit.** Stage every allocation, counter, claim,
   model entry, registry mutation, and live lock before a single publish point.
5. **Compatibility drift.** Keep direct resource tests and golden records on
   the original path, and run them after every phase. No identity-model wrapper
   may replace baseline behavior in v0.2.
6. **Overclaiming safety or optimality.** Describe results as certified under
   the declared model; retain process-local and trusted-evidence boundaries.

## 8. Phase handoff record

At each phase completion, report:

1. Files and public APIs added or changed.
2. Conformance vectors, tests, seeds, and exact commands run.
3. Exit-gate status and any blocker or deviation.
4. Benchmark evidence with environment and limitations, or state “not
   measured”.
5. Decisions added to `docs/decisions.md` and migration impact.
6. Remaining risk and the next phase that depends on its resolution.

Do not mark v0.2.0 ready until P0–P4 pass. Do not bundle the Footprint bridge
into that release.
